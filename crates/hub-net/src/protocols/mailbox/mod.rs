use std::{collections::BTreeSet, fmt, future::Future, net::IpAddr, time::Duration};

use hub_core::{
    bounded::BoundedVec,
    codec::{WireBody, decode_canonical_body, encode_canonical_body},
    control::MailboxCommand,
    frame::FRAME_HEADER_LEN,
    hub_card::HubCard,
    ids::{MailboxItemId, MailboxRequestId},
    limits::{
        ARTIFACT_AUTHORITY_SESSION_BYTES, MAILBOX_COMMAND_BODY_BYTES, MAILBOX_SUBMIT_BODY_BYTES,
    },
    mailbox::{
        DecodedMailboxIntent, DecodedMailboxRecord, MAX_MAILBOX_FETCH_ITEMS,
        MailboxAuthorizedRequest, MailboxFetchComplete, MailboxFetchItem, MailboxOutcomeResponse,
        MailboxRecord, MailboxResolveQueryKind, MailboxResolveRequest, MailboxResolveResponse,
        MailboxResolverAuthority, MailboxResolverGovernancePage, MailboxSubmitRequest,
        derive_mailbox_payload_hash, derive_mailbox_receipt_item_id, mailbox_packet_item_id,
    },
    manifest::{DeviceRouteEnvelope, ManifestGovernanceProof},
    packet::PacketEnvelope,
    receipt::Receipt,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityEvidenceSlots, ArtifactAuthorityPagePlan,
        ArtifactKind, ArtifactSubject, FinalizedArtifactAuthorityEvidence,
    },
    space_mailbox::SpaceMailboxObject,
    space_mailbox_wire::{
        SpaceMailboxBodyResponse, SpaceMailboxCancelRequest, SpaceMailboxCancelResponse,
        SpaceMailboxFetchItem, SpaceMailboxSubmitRequest, SpaceMailboxSubmitResponse,
    },
    wire::{MailboxItemKind, MailboxOperation, MailboxOutcome, MailboxRecordRole},
};
use iroh::protocol::AcceptError;
use n0_future::{FuturesUnordered, StreamExt};

use crate::{
    AuthenticatedTransportPeer, AuthorityExchangeDeadline, AuthorityExchangeFrameBudget,
    AuthorityExchangePolicy, AuthorityTransferPermit, FrameIoError, HubBiStream, HubConnection,
    HubProtocolHandler, HubStreamError, HubTransportPath, ProtocolLimits,
    read_frame_with_authority_exchange_admission, read_frame_with_authority_exchange_budget,
    write_wire_body,
};

use super::artifact_authority::{InboundArtifactAuthority, OutboundArtifactAuthority};

mod client;

pub use client::{
    MailboxClient, MailboxClientError, UnverifiedMailboxFetchResult, UnverifiedMailboxResolveResult,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a mailbox connection may carry no request before the server
/// closes it. A client reuses one only while it idled for less
/// ([`client::MAX_REUSE_IDLE`]), so a reused connection never meets this
/// close mid-request.
const CONNECTION_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_MAILBOX_RESOLVER_GOVERNANCE_SESSION_BYTES: usize = 128 * 1024 * 1024;
/// Covers one maximum 64 MiB authority closure, its item frame, and fetch framing.
pub const MAX_MAILBOX_FETCH_RESPONSE_BYTES: usize = ARTIFACT_AUTHORITY_SESSION_BYTES;

#[derive(Clone, PartialEq, Eq)]
pub enum MailboxItemFrame {
    Packet(PacketEnvelope),
    Receipt(Receipt),
}

#[derive(Clone, Copy)]
pub enum MailboxFetchItemBody<'a> {
    Packet(&'a PacketEnvelope),
    Receipt(&'a Receipt),
}

impl fmt::Debug for MailboxItemFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MailboxItemFrame")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}

impl MailboxItemFrame {
    #[must_use]
    pub const fn kind(&self) -> MailboxItemKind {
        match self {
            Self::Packet(_) => MailboxItemKind::PACKET,
            Self::Receipt(_) => MailboxItemKind::RECEIPT,
        }
    }

    pub fn item_id(&self) -> Result<MailboxItemId, MailboxProtocolServiceError> {
        match self {
            Self::Packet(packet) => Ok(mailbox_packet_item_id(packet.packet_id)),
            Self::Receipt(receipt) => derive_mailbox_receipt_item_id(receipt)
                .map_err(|_| MailboxProtocolServiceError::InvalidResponse),
        }
    }
}

pub enum MailboxProtocolRequest {
    Resolve {
        request_id: MailboxRequestId,
        request: MailboxResolveRequest,
    },
    ResolverUpdate {
        request_id: MailboxRequestId,
        request: Box<MailboxAuthorizedRequest>,
        card: Box<HubCard>,
        pages: Vec<MailboxResolverGovernancePage>,
    },
    Submit {
        request_id: MailboxRequestId,
        request: Box<MailboxSubmitRequest>,
        item: Box<MailboxItemFrame>,
        authority: FinalizedArtifactAuthorityEvidence,
    },
    Authorized {
        request_id: MailboxRequestId,
        operation: MailboxOperation,
        request: Box<MailboxAuthorizedRequest>,
        authority: Option<FinalizedArtifactAuthorityEvidence>,
    },
    /// A signed Space submit and the object it names, its stream's `ITEM`
    /// record.
    SpaceSubmit {
        request_id: MailboxRequestId,
        request: Box<SpaceMailboxSubmitRequest>,
        object: Box<SpaceMailboxObject>,
    },
    SpaceCancel {
        request_id: MailboxRequestId,
        request: Box<SpaceMailboxCancelRequest>,
    },
}

impl fmt::Debug for MailboxProtocolRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MailboxProtocolRequest")
            .field("operation", &self.operation())
            .finish_non_exhaustive()
    }
}

impl MailboxProtocolRequest {
    #[must_use]
    pub const fn request_id(&self) -> MailboxRequestId {
        match self {
            Self::Resolve { request_id, .. }
            | Self::ResolverUpdate { request_id, .. }
            | Self::Submit { request_id, .. }
            | Self::Authorized { request_id, .. }
            | Self::SpaceSubmit { request_id, .. }
            | Self::SpaceCancel { request_id, .. } => *request_id,
        }
    }

    #[must_use]
    pub const fn operation(&self) -> MailboxOperation {
        match self {
            Self::Resolve { .. } => MailboxOperation::RESOLVE,
            Self::ResolverUpdate { .. } => MailboxOperation::RESOLVER_UPDATE,
            Self::Submit { .. } => MailboxOperation::SUBMIT,
            Self::Authorized { operation, .. } => *operation,
            Self::SpaceSubmit { .. } => MailboxOperation::SPACE_SUBMIT,
            Self::SpaceCancel { .. } => MailboxOperation::SPACE_CANCEL,
        }
    }
}

pub struct MailboxFetchFrame {
    pub header: MailboxFetchItem,
    pub item: MailboxItemFrame,
    pub authority: ArtifactAuthorityPagePlan,
}

pub struct UnverifiedMailboxFetchFrame {
    pub header: MailboxFetchItem,
    pub item: MailboxItemFrame,
    pub authority: FinalizedArtifactAuthorityEvidence,
}

impl fmt::Debug for MailboxFetchFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MailboxFetchFrame")
            .field("kind", &self.item.kind())
            .finish_non_exhaustive()
    }
}

pub type MailboxFetchResponseFrames = BoundedVec<MailboxFetchFrame, MAX_MAILBOX_FETCH_ITEMS>;
pub type MailboxFetchFrames = BoundedVec<UnverifiedMailboxFetchFrame, MAX_MAILBOX_FETCH_ITEMS>;
/// The Space entries of one fetch, each one `ITEM` record with no frame after
/// it; they share the fetch's lease and item count with the direct items.
pub type MailboxSpaceFetchItems = BoundedVec<SpaceMailboxFetchItem, MAX_MAILBOX_FETCH_ITEMS>;

pub enum MailboxProtocolResponse {
    Resolve {
        request_id: MailboxRequestId,
        response: MailboxResolveResponse,
        card: Option<Box<HubCard>>,
        route: Option<Box<DeviceRouteEnvelope>>,
    },
    Outcome {
        operation: MailboxOperation,
        request_id: MailboxRequestId,
        response: MailboxOutcomeResponse,
    },
    Fetch {
        request_id: MailboxRequestId,
        items: MailboxFetchResponseFrames,
        space_items: MailboxSpaceFetchItems,
        complete: MailboxFetchComplete,
    },
    SpaceSubmit {
        request_id: MailboxRequestId,
        response: SpaceMailboxSubmitResponse,
    },
    SpaceBody {
        request_id: MailboxRequestId,
        response: Box<SpaceMailboxBodyResponse>,
    },
    SpaceCancel {
        request_id: MailboxRequestId,
        response: SpaceMailboxCancelResponse,
    },
}

impl MailboxProtocolResponse {
    #[must_use]
    pub const fn request_id(&self) -> MailboxRequestId {
        match self {
            Self::Resolve { request_id, .. }
            | Self::Outcome { request_id, .. }
            | Self::Fetch { request_id, .. }
            | Self::SpaceSubmit { request_id, .. }
            | Self::SpaceBody { request_id, .. }
            | Self::SpaceCancel { request_id, .. } => *request_id,
        }
    }

    #[must_use]
    pub fn outcome(&self) -> MailboxOutcome {
        match self {
            Self::Resolve { response, .. } => response.outcome,
            Self::Outcome { response, .. } => response.outcome,
            Self::Fetch { complete, .. } => complete.outcome,
            Self::SpaceSubmit { response, .. } => response.outcome,
            Self::SpaceBody { response, .. } => response.outcome,
            Self::SpaceCancel { response, .. } => response.outcome,
        }
    }
}

impl fmt::Debug for MailboxProtocolResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (operation, item_count) = match self {
            Self::Resolve { .. } => (MailboxOperation::RESOLVE, None),
            Self::Outcome { operation, .. } => (*operation, None),
            Self::Fetch { complete, .. } => (MailboxOperation::FETCH, Some(complete.item_count)),
            Self::SpaceSubmit { .. } => (MailboxOperation::SPACE_SUBMIT, None),
            Self::SpaceBody { .. } => (MailboxOperation::SPACE_BODY, None),
            Self::SpaceCancel { .. } => (MailboxOperation::SPACE_CANCEL, None),
        };
        let outcome = self.outcome();
        let mut debug = formatter.debug_struct("MailboxProtocolResponse");
        debug
            .field("operation", &operation)
            .field("outcome", &outcome);
        if let Some(item_count) = item_count {
            debug.field("item_count", &item_count);
        }
        debug.finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct MailboxPeer {
    transport: AuthenticatedTransportPeer,
    direct_ip: Option<IpAddr>,
    selected_path: HubTransportPath,
}

impl fmt::Debug for MailboxPeer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MailboxPeer")
            .finish_non_exhaustive()
    }
}

impl MailboxPeer {
    fn from_connection(connection: &HubConnection) -> Self {
        let selected = connection.selected_transport();
        Self {
            transport: AuthenticatedTransportPeer::from_connection(connection),
            direct_ip: selected.direct_ip,
            selected_path: selected.path,
        }
    }

    #[must_use]
    pub const fn transport(self) -> AuthenticatedTransportPeer {
        self.transport
    }

    #[must_use]
    pub const fn direct_ip(self) -> Option<IpAddr> {
        self.direct_ip
    }

    #[must_use]
    pub const fn selected_path(self) -> HubTransportPath {
        self.selected_path
    }
}

pub trait MailboxProtocolService: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: MailboxPeer,
        request: MailboxProtocolRequest,
    ) -> impl Future<Output = Result<MailboxProtocolResponse, MailboxProtocolServiceError>> + Send;
}

/// Serves mailbox requests, one per stream, on a connection a client reuses
/// until it idles out; the connection's [`ProtocolLimits`] bound it.
#[derive(Debug)]
pub struct MailboxProtocolHandler<S> {
    service: S,
    deadline_policy: AuthorityExchangePolicy,
}

impl<S> MailboxProtocolHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            deadline_policy: mailbox_deadline_policy(),
        }
    }

    #[must_use]
    pub fn with_deadline_policy(mut self, deadline_policy: AuthorityExchangePolicy) -> Self {
        self.deadline_policy = deadline_policy;
        self
    }
}

impl<S: MailboxProtocolService> HubProtocolHandler for MailboxProtocolHandler<S> {
    /// Serves the connection's streams concurrently, up to its stream limit,
    /// until the client closes it or it idles out. The first request must
    /// arrive within the handshake deadline. A failed request ends the
    /// connection; the client reconnects.
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let limits = connection.limits();
        let first = tokio::time::timeout(limits.post_alpn_accept_timeout, connection.accept_bi())
            .await
            .map_err(|_| AcceptError::from_err(FrameIoError::ReadTimeout))?
            .map_err(AcceptError::from_err)?;
        let mut requests = FuturesUnordered::new();
        requests.push(self.serve(&connection, first, limits));
        loop {
            let next = if requests.is_empty() {
                match tokio::time::timeout(CONNECTION_IDLE_TIMEOUT, connection.accept_bi()).await {
                    Ok(next) => next,
                    Err(_) => {
                        connection.close(0u8.into(), b"mailbox idle");
                        return Ok(());
                    }
                }
            } else {
                tokio::select! {
                    next = connection.accept_bi() => next,
                    Some(served) = requests.next() => {
                        served?;
                        continue;
                    }
                }
            };
            match next {
                Ok(stream) => requests.push(self.serve(&connection, stream, limits)),
                // A stream past the limit was refused; the connection stays.
                Err(HubStreamError::Resource(_)) => {}
                Err(_) => return Ok(()),
            }
        }
    }
}

impl<S: MailboxProtocolService> MailboxProtocolHandler<S> {
    /// Answers the one request `stream` carries.
    async fn serve(
        &self,
        connection: &HubConnection,
        mut stream: HubBiStream,
        limits: ProtocolLimits,
    ) -> Result<(), AcceptError> {
        let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)
            .map_err(AcceptError::from_err)?;
        let mut authority_admission = connection.authority_transfer_resources().begin_transfer();
        let request = read_request(&mut stream, deadline, &mut authority_admission).await?;
        tokio::time::timeout_at(
            request.phase_deadline,
            stream.require_request_end(FINISH_TIMEOUT),
        )
        .await
        .map_err(|_| AcceptError::from_err(FrameIoError::ReadTimeout))?
        .map_err(AcceptError::from_err)?;
        let request_bytes = request.admitted_bytes;
        let request_phase_deadline = request.phase_deadline;
        let request = request
            .pending
            .finalize_after_request_end()
            .map_err(AcceptError::from_err)?;
        let peer = MailboxPeer::from_connection(connection);
        let expectation =
            ResponseExpectation::from_request(&request).map_err(AcceptError::from_err)?;
        let response = tokio::time::timeout_at(
            request_phase_deadline,
            tokio::time::timeout(
                self.deadline_policy.service_allowance(),
                self.service.handle(peer, request),
            ),
        )
        .await
        .map_err(|_| AcceptError::from_err(FrameIoError::ReadTimeout))?
        .map_err(|_| AcceptError::from_err(FrameIoError::ReadTimeout))?
        .map_err(AcceptError::from_err)?;
        drop(authority_admission);
        validate_response(expectation, &response).map_err(AcceptError::from_err)?;
        let response_bytes = response_wire_bytes(&response).map_err(AcceptError::from_err)?;
        let response_deadline = mailbox_phase_deadline(
            deadline,
            checked_mailbox_bytes(request_bytes, response_bytes).map_err(AcceptError::from_err)?,
        )
        .map_err(AcceptError::from_err)?;
        tokio::time::timeout_at(
            response_deadline,
            write_response(&mut stream, &response, limits),
        )
        .await
        .map_err(|_| AcceptError::from_err(FrameIoError::WriteTimeout))??;
        let response_finish_timeout = response_deadline
            .checked_duration_since(tokio::time::Instant::now())
            .filter(|duration| !duration.is_zero())
            .ok_or_else(|| AcceptError::from_err(FrameIoError::WriteTimeout))?;
        tokio::time::timeout_at(
            response_deadline,
            stream.finish_response(response_finish_timeout),
        )
        .await
        .map_err(|_| AcceptError::from_err(FrameIoError::WriteTimeout))?
        .map_err(AcceptError::from_err)
    }
}

enum PendingMailboxProtocolRequest {
    Ready(MailboxProtocolRequest),
    Submit {
        request_id: MailboxRequestId,
        request: Box<MailboxSubmitRequest>,
        item: Box<MailboxItemFrame>,
        authority: InboundArtifactAuthority,
    },
    Mutation {
        request_id: MailboxRequestId,
        operation: MailboxOperation,
        request: Box<MailboxAuthorizedRequest>,
        authority: InboundArtifactAuthority,
    },
}

impl PendingMailboxProtocolRequest {
    fn finalize_after_request_end(
        self,
    ) -> Result<MailboxProtocolRequest, MailboxProtocolServiceError> {
        match self {
            Self::Ready(request) => Ok(request),
            Self::Submit {
                request_id,
                request,
                item,
                authority,
            } => Ok(MailboxProtocolRequest::Submit {
                request_id,
                request,
                item,
                authority: authority.accept_eof_and_finalize()?,
            }),
            Self::Mutation {
                request_id,
                operation,
                request,
                authority,
            } => Ok(MailboxProtocolRequest::Authorized {
                request_id,
                operation,
                request,
                authority: Some(authority.accept_eof_and_finalize()?),
            }),
        }
    }
}

struct MailboxInboundRequest {
    pending: PendingMailboxProtocolRequest,
    phase_deadline: tokio::time::Instant,
    admitted_bytes: u64,
}

async fn read_request(
    stream: &mut crate::HubBiStream,
    deadline: AuthorityExchangeDeadline,
    authority_admission: &mut AuthorityTransferPermit,
) -> Result<MailboxInboundRequest, AcceptError> {
    let initial_phase = mailbox_phase_deadline(
        deadline,
        u64::try_from(FRAME_HEADER_LEN + MAILBOX_COMMAND_BODY_BYTES)
            .map_err(AcceptError::from_err)?,
    )
    .map_err(AcceptError::from_err)?;
    let mut budget = AuthorityExchangeFrameBudget::new(ARTIFACT_AUTHORITY_SESSION_BYTES);
    let carrier: MailboxCommand =
        read_mailbox_session_body(stream, deadline, initial_phase, &mut budget)
            .await
            .map_err(AcceptError::from_err)?;
    let record = carrier.decode_record().map_err(AcceptError::from_err)?;
    let request_id = record.request_id;
    let operation = record.operation;
    match record.decode_payload().map_err(AcceptError::from_err)? {
        DecodedMailboxRecord::ResolveRequest(request) => mailbox_inbound_request(
            PendingMailboxProtocolRequest::Ready(MailboxProtocolRequest::Resolve {
                request_id,
                request,
            }),
            deadline,
            &budget,
        )
        .map_err(AcceptError::from_err),
        DecodedMailboxRecord::SubmitRequest(request) => {
            let allowance = artifact_authority_allowance(&request.authority.carrier)
                .map_err(AcceptError::from_err)?;
            let item_phase = mailbox_phase_deadline(
                deadline,
                checked_mailbox_bytes(
                    u64::try_from(budget.used_bytes()).map_err(AcceptError::from_err)?,
                    checked_mailbox_bytes(
                        u64::try_from(FRAME_HEADER_LEN + MAILBOX_SUBMIT_BODY_BYTES)
                            .map_err(AcceptError::from_err)?,
                        allowance,
                    )
                    .map_err(AcceptError::from_err)?,
                )
                .map_err(AcceptError::from_err)?,
            )
            .map_err(AcceptError::from_err)?;
            let item = match request.item_kind {
                MailboxItemKind::PACKET => MailboxItemFrame::Packet(
                    read_mailbox_session_body(stream, deadline, item_phase, &mut budget)
                        .await
                        .map_err(AcceptError::from_err)?,
                ),
                MailboxItemKind::RECEIPT => MailboxItemFrame::Receipt(
                    read_mailbox_session_body(stream, deadline, item_phase, &mut budget)
                        .await
                        .map_err(AcceptError::from_err)?,
                ),
                _ => {
                    return Err(AcceptError::from_err(
                        MailboxProtocolServiceError::InvalidRequest,
                    ));
                }
            };
            if item.kind() != request.item_kind
                || item.item_id().map_err(AcceptError::from_err)? != request.item_id
            {
                return Err(AcceptError::from_err(
                    MailboxProtocolServiceError::InvalidRequest,
                ));
            }
            validate_item_authority(&request.authority, &item).map_err(AcceptError::from_err)?;
            let phase = mailbox_phase_deadline(
                deadline,
                checked_mailbox_bytes(
                    u64::try_from(budget.used_bytes()).map_err(AcceptError::from_err)?,
                    allowance,
                )
                .map_err(AcceptError::from_err)?,
            )
            .map_err(AcceptError::from_err)?;
            let authority = read_artifact_authority_pages(
                stream,
                &request.authority.carrier,
                deadline,
                phase,
                &mut budget,
                authority_admission,
            )
            .await
            .map_err(AcceptError::from_err)?;
            mailbox_inbound_request(
                PendingMailboxProtocolRequest::Submit {
                    request_id,
                    request: Box::new(request),
                    item: Box::new(item),
                    authority,
                },
                deadline,
                &budget,
            )
            .map_err(AcceptError::from_err)
        }
        DecodedMailboxRecord::AuthorizedRequest(request)
            if operation == MailboxOperation::RESOLVER_UPDATE =>
        {
            let phase = mailbox_phase_deadline(
                deadline,
                u64::try_from(MAX_MAILBOX_RESOLVER_GOVERNANCE_SESSION_BYTES)
                    .map_err(AcceptError::from_err)?,
            )
            .map_err(AcceptError::from_err)?;
            let card = read_mailbox_session_body(stream, deadline, phase, &mut budget)
                .await
                .map_err(AcceptError::from_err)?;
            let DecodedMailboxIntent::ResolverUpdate(intent) =
                request.decode_intent().map_err(AcceptError::from_err)?
            else {
                return Err(AcceptError::from_err(
                    MailboxProtocolServiceError::InvalidRequest,
                ));
            };
            let encoded_card = encode_canonical_body(&card).map_err(AcceptError::from_err)?;
            if intent.hub_card_hash != derive_mailbox_payload_hash(&encoded_card) {
                return Err(AcceptError::from_err(
                    MailboxProtocolServiceError::InvalidRequest,
                ));
            }
            let pages = read_resolver_governance_pages(
                stream,
                deadline,
                phase,
                &mut budget,
                authority_admission,
                &request,
                &card,
                &intent.authority,
            )
            .await?;
            mailbox_inbound_request(
                PendingMailboxProtocolRequest::Ready(MailboxProtocolRequest::ResolverUpdate {
                    request_id,
                    request,
                    card: Box::new(card),
                    pages,
                }),
                deadline,
                &budget,
            )
            .map_err(AcceptError::from_err)
        }
        DecodedMailboxRecord::AuthorizedRequest(request) => {
            if matches!(
                operation,
                MailboxOperation::REFRESH | MailboxOperation::DELETE
            ) {
                let carrier =
                    mutation_authority_carrier(&request).map_err(AcceptError::from_err)?;
                let allowance =
                    artifact_authority_allowance(&carrier).map_err(AcceptError::from_err)?;
                let phase = mailbox_phase_deadline(
                    deadline,
                    checked_mailbox_bytes(
                        u64::try_from(budget.used_bytes()).map_err(AcceptError::from_err)?,
                        allowance,
                    )
                    .map_err(AcceptError::from_err)?,
                )
                .map_err(AcceptError::from_err)?;
                let authority = read_artifact_authority_pages(
                    stream,
                    &carrier,
                    deadline,
                    phase,
                    &mut budget,
                    authority_admission,
                )
                .await
                .map_err(AcceptError::from_err)?;
                mailbox_inbound_request(
                    PendingMailboxProtocolRequest::Mutation {
                        request_id,
                        operation,
                        request,
                        authority,
                    },
                    deadline,
                    &budget,
                )
                .map_err(AcceptError::from_err)
            } else {
                mailbox_inbound_request(
                    PendingMailboxProtocolRequest::Ready(MailboxProtocolRequest::Authorized {
                        request_id,
                        operation,
                        request,
                        authority: None,
                    }),
                    deadline,
                    &budget,
                )
                .map_err(AcceptError::from_err)
            }
        }
        DecodedMailboxRecord::SpaceSubmitRequest(request) => {
            let object_phase = mailbox_phase_deadline(
                deadline,
                checked_mailbox_bytes(
                    u64::try_from(budget.used_bytes()).map_err(AcceptError::from_err)?,
                    u64::try_from(FRAME_HEADER_LEN + MAILBOX_COMMAND_BODY_BYTES)
                        .map_err(AcceptError::from_err)?,
                )
                .map_err(AcceptError::from_err)?,
            )
            .map_err(AcceptError::from_err)?;
            let carrier: MailboxCommand =
                read_mailbox_session_body(stream, deadline, object_phase, &mut budget)
                    .await
                    .map_err(AcceptError::from_err)?;
            let object_record = carrier.decode_record().map_err(AcceptError::from_err)?;
            if object_record.role != MailboxRecordRole::ITEM
                || object_record.operation != MailboxOperation::SPACE_SUBMIT
                || object_record.request_id != request_id
            {
                return Err(AcceptError::from_err(
                    MailboxProtocolServiceError::InvalidRequest,
                ));
            }
            let DecodedMailboxRecord::SpaceSubmitObject(object) = object_record
                .decode_payload()
                .map_err(AcceptError::from_err)?
            else {
                return Err(AcceptError::from_err(
                    MailboxProtocolServiceError::InvalidRequest,
                ));
            };
            mailbox_inbound_request(
                PendingMailboxProtocolRequest::Ready(MailboxProtocolRequest::SpaceSubmit {
                    request_id,
                    request,
                    object,
                }),
                deadline,
                &budget,
            )
            .map_err(AcceptError::from_err)
        }
        DecodedMailboxRecord::SpaceCancelRequest(request) => mailbox_inbound_request(
            PendingMailboxProtocolRequest::Ready(MailboxProtocolRequest::SpaceCancel {
                request_id,
                request,
            }),
            deadline,
            &budget,
        )
        .map_err(AcceptError::from_err),
        _ => Err(AcceptError::from_err(
            MailboxProtocolServiceError::InvalidRequest,
        )),
    }
}

async fn read_artifact_authority_pages(
    stream: &mut crate::HubBiStream,
    carrier: &ArtifactAuthorityCarrier,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: tokio::time::Instant,
    budget: &mut AuthorityExchangeFrameBudget,
    authority_admission: &mut AuthorityTransferPermit,
) -> Result<InboundArtifactAuthority, FrameIoError> {
    let mut authority = InboundArtifactAuthority::new(carrier)?;
    while !authority.pages_complete() {
        let header_deadline = deadline.frame_deadline(
            tokio::time::Instant::now(),
            FRAME_HEADER_LEN as u64,
            ARTIFACT_AUTHORITY_SESSION_BYTES as u64,
            phase_deadline,
        )?;
        let page = read_frame_with_authority_exchange_admission(
            stream.recv_mut(),
            &[hub_core::message::MessageType::ArtifactAuthority],
            header_deadline,
            phase_deadline,
            deadline,
            budget,
            authority_admission,
        )
        .await?
        .decode()?;
        authority.accept_page(&page)?;
    }
    Ok(authority)
}

fn mailbox_inbound_request(
    pending: PendingMailboxProtocolRequest,
    deadline: AuthorityExchangeDeadline,
    budget: &AuthorityExchangeFrameBudget,
) -> Result<MailboxInboundRequest, FrameIoError> {
    let admitted_bytes = u64::try_from(budget.used_bytes())
        .map_err(|_| crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    Ok(MailboxInboundRequest {
        pending,
        phase_deadline: mailbox_phase_deadline(deadline, admitted_bytes)?,
        admitted_bytes,
    })
}

fn mailbox_phase_deadline(
    deadline: AuthorityExchangeDeadline,
    bytes: u64,
) -> Result<tokio::time::Instant, FrameIoError> {
    if bytes > ARTIFACT_AUTHORITY_SESSION_BYTES as u64 {
        return Err(crate::ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    deadline
        .cumulative_deadline(bytes, ARTIFACT_AUTHORITY_SESSION_BYTES as u64)
        .map_err(FrameIoError::from)
}

fn checked_mailbox_bytes(left: u64, right: u64) -> Result<u64, FrameIoError> {
    let total = left
        .checked_add(right)
        .ok_or(crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    if total > ARTIFACT_AUTHORITY_SESSION_BYTES as u64 {
        return Err(crate::ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    Ok(total)
}

fn artifact_authority_allowance(carrier: &ArtifactAuthorityCarrier) -> Result<u64, FrameIoError> {
    hub_core::sender_authority::proofless_artifact_authority_page_wire_allowance(carrier)
        .map_err(|_| super::artifact_authority::invalid_artifact_authority())
}

async fn read_mailbox_session_body<T: WireBody>(
    stream: &mut crate::HubBiStream,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: tokio::time::Instant,
    budget: &mut AuthorityExchangeFrameBudget,
) -> Result<T, FrameIoError> {
    let header_deadline = deadline.frame_deadline(
        tokio::time::Instant::now(),
        FRAME_HEADER_LEN as u64,
        ARTIFACT_AUTHORITY_SESSION_BYTES as u64,
        phase_deadline,
    )?;
    read_frame_with_authority_exchange_budget(
        stream.recv_mut(),
        &[T::MESSAGE_TYPE],
        header_deadline,
        phase_deadline,
        deadline,
        budget,
    )
    .await?
    .decode()
}

fn response_wire_bytes(response: &MailboxProtocolResponse) -> Result<u64, FrameIoError> {
    let bytes = match response {
        MailboxProtocolResponse::Resolve {
            request_id,
            response,
            card,
            route,
        } => {
            let record = MailboxRecord::from_selected(
                MailboxRecordRole::RESPONSE,
                MailboxOperation::RESOLVE,
                *request_id,
                response,
            )
            .map_err(|_| {
                FrameIoError::from(
                    crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow,
                )
            })?;
            let command = MailboxCommand::from_record(&record).map_err(|_| {
                FrameIoError::from(
                    crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow,
                )
            })?;
            let total = framed_mailbox_body_bytes(&command)?;
            let total = match card {
                Some(card) => {
                    checked_mailbox_bytes(total, framed_mailbox_body_bytes(card.as_ref())?)?
                }
                None => total,
            };
            match route {
                Some(route) => {
                    checked_mailbox_bytes(total, framed_mailbox_body_bytes(route.as_ref())?)?
                }
                None => total,
            }
        }
        MailboxProtocolResponse::Outcome {
            operation,
            request_id,
            response,
        } => {
            let record = MailboxRecord::from_selected(
                MailboxRecordRole::RESPONSE,
                *operation,
                *request_id,
                response,
            )
            .map_err(|_| {
                FrameIoError::from(
                    crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow,
                )
            })?;
            framed_mailbox_body_bytes(&MailboxCommand::from_record(&record).map_err(|_| {
                FrameIoError::from(
                    crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow,
                )
            })?)?
        }
        MailboxProtocolResponse::Fetch {
            request_id,
            items,
            space_items,
            complete,
        } => {
            let current = items
                .as_slice()
                .iter()
                .try_fold(0_usize, |current, item| {
                    reserve_fetch_response_bytes(current, *request_id, item)
                })
                .and_then(|current| {
                    space_items
                        .as_slice()
                        .iter()
                        .try_fold(current, |current, item| {
                            reserve_space_fetch_response_bytes(current, *request_id, item)
                        })
                })
                .map_err(|_| {
                    FrameIoError::from(crate::ProtocolResourceError::AuthorityExchangeByteLimit)
                })?;
            u64::try_from(
                reserve_fetch_complete_response_bytes(current, *request_id, complete).map_err(
                    |_| {
                        FrameIoError::from(crate::ProtocolResourceError::AuthorityExchangeByteLimit)
                    },
                )?,
            )
            .map_err(|_| {
                FrameIoError::from(
                    crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow,
                )
            })?
        }
        MailboxProtocolResponse::SpaceSubmit {
            request_id,
            response,
        } => framed_response_record_bytes(MailboxOperation::SPACE_SUBMIT, *request_id, response)?,
        MailboxProtocolResponse::SpaceBody {
            request_id,
            response,
        } => framed_response_record_bytes(
            MailboxOperation::SPACE_BODY,
            *request_id,
            response.as_ref(),
        )?,
        MailboxProtocolResponse::SpaceCancel {
            request_id,
            response,
        } => framed_response_record_bytes(MailboxOperation::SPACE_CANCEL, *request_id, response)?,
    };
    if bytes > ARTIFACT_AUTHORITY_SESSION_BYTES as u64 {
        return Err(crate::ProtocolResourceError::AuthorityExchangeByteLimit.into());
    }
    Ok(bytes)
}

/// The framed bytes of a response that is one `RESPONSE` record.
fn framed_response_record_bytes<T: hub_core::codec::CanonicalBody>(
    operation: MailboxOperation,
    request_id: MailboxRequestId,
    response: &T,
) -> Result<u64, FrameIoError> {
    let record =
        MailboxRecord::from_selected(MailboxRecordRole::RESPONSE, operation, request_id, response)
            .map_err(|_| {
                FrameIoError::from(
                    crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow,
                )
            })?;
    framed_mailbox_body_bytes(&MailboxCommand::from_record(&record).map_err(|_| {
        FrameIoError::from(crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow)
    })?)
}

fn framed_mailbox_body_bytes<T: hub_core::codec::CanonicalBody>(
    value: &T,
) -> Result<u64, FrameIoError> {
    let body = encode_canonical_body(value).map_err(FrameIoError::Canonical)?;
    u64::try_from(
        FRAME_HEADER_LEN
            .checked_add(body.len())
            .ok_or(crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?,
    )
    .map_err(|_| crate::ProtocolResourceError::AuthorityExchangeArithmeticOverflow.into())
}

pub(crate) fn mutation_authority_carrier(
    request: &MailboxAuthorizedRequest,
) -> Result<ArtifactAuthorityCarrier, MailboxProtocolServiceError> {
    let authority = match request
        .decode_intent()
        .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?
    {
        DecodedMailboxIntent::Refresh(intent) => {
            intent
                .authority
                .validate_for_item(intent.item_kind, intent.item_id)
                .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?;
            intent.authority
        }
        DecodedMailboxIntent::Delete(intent) => {
            intent
                .authority
                .validate_for_item(intent.item_kind, intent.item_id)
                .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?;
            intent.authority
        }
        _ => return Err(MailboxProtocolServiceError::InvalidRequest),
    };
    Ok(ArtifactAuthorityCarrier {
        version: authority.version,
        subject: authority.subject,
        historical_evidence_ref: 0,
        current: Some(authority.current),
        evidence: ArtifactAuthorityEvidenceSlots::new(vec![authority.evidence])
            .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?,
    })
}

pub(crate) fn validate_item_authority(
    authority: &hub_core::mailbox::MailboxItemAuthority,
    item: &MailboxItemFrame,
) -> Result<(), MailboxProtocolServiceError> {
    authority
        .validate_for_item(item.kind(), item.item_id()?)
        .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?;
    let subject = match item {
        MailboxItemFrame::Packet(packet) => ArtifactSubject::packet(packet.packet_id),
        MailboxItemFrame::Receipt(receipt) => ArtifactSubject::receipt(
            hub_core::manifest_authority::derive_receipt_authority_subject_id(receipt)
                .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?,
        ),
    };
    let kind = match item {
        MailboxItemFrame::Packet(_) => ArtifactKind::PACKET,
        MailboxItemFrame::Receipt(_) => ArtifactKind::RECEIPT,
    };
    if authority.kind != kind || authority.carrier.subject != subject {
        return Err(MailboxProtocolServiceError::InvalidRequest);
    }
    Ok(())
}

// Keep the exchange limits, admission permit and authority bindings explicit at this read boundary.
#[allow(clippy::too_many_arguments)]
async fn read_resolver_governance_pages(
    stream: &mut crate::HubBiStream,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: tokio::time::Instant,
    budget: &mut AuthorityExchangeFrameBudget,
    authority_admission: &mut AuthorityTransferPermit,
    request: &MailboxAuthorizedRequest,
    card: &HubCard,
    authority: &MailboxResolverAuthority,
) -> Result<Vec<MailboxResolverGovernancePage>, AcceptError> {
    if matches!(authority, MailboxResolverAuthority::Inline) {
        validate_resolver_update_pages(request, card, &[]).map_err(AcceptError::from_err)?;
        return Ok(Vec::new());
    }
    let mut reader = ResolverGovernancePageReader::new(request, card, authority)
        .map_err(AcceptError::from_err)?;
    let mut pages = Vec::new();
    loop {
        let header_deadline = deadline
            .frame_deadline(
                tokio::time::Instant::now(),
                FRAME_HEADER_LEN as u64,
                ARTIFACT_AUTHORITY_SESSION_BYTES as u64,
                phase_deadline,
            )
            .map_err(AcceptError::from_err)?;
        let page: MailboxResolverGovernancePage = read_frame_with_authority_exchange_admission(
            stream.recv_mut(),
            &[hub_core::message::MessageType::MailboxResolverGovernance],
            header_deadline,
            phase_deadline,
            deadline,
            budget,
            authority_admission,
        )
        .await
        .map_err(AcceptError::from_err)?
        .decode()
        .map_err(AcceptError::from_err)?;
        let complete = reader.accept(&page).map_err(AcceptError::from_err)?;
        pages.push(page);
        if complete {
            return Ok(pages);
        }
    }
}

pub(crate) fn validate_resolver_update_pages(
    request: &MailboxAuthorizedRequest,
    card: &HubCard,
    pages: &[MailboxResolverGovernancePage],
) -> Result<(), MailboxProtocolServiceError> {
    let authority = resolver_update_authority(request, card)?;
    match authority {
        MailboxResolverAuthority::Inline => {
            if card.unsigned.inline_manifest_proof.is_none()
                || request.manifest_proof.is_none()
                || !pages.is_empty()
            {
                return Err(MailboxProtocolServiceError::InvalidRequest);
            }
            Ok(())
        }
        MailboxResolverAuthority::PagedClosure { .. } => {
            if card.unsigned.inline_manifest_proof.is_some()
                || request.manifest_proof.is_some()
                || pages.is_empty()
            {
                return Err(MailboxProtocolServiceError::InvalidRequest);
            }
            let mut reader = ResolverGovernancePageReader::new(request, card, &authority)?;
            for page in pages {
                reader.accept(page)?;
            }
            if !reader.complete {
                return Err(MailboxProtocolServiceError::InvalidRequest);
            }
            Ok(())
        }
    }
}

fn resolver_update_authority(
    request: &MailboxAuthorizedRequest,
    card: &HubCard,
) -> Result<MailboxResolverAuthority, MailboxProtocolServiceError> {
    request
        .validate_shape()
        .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?;
    let DecodedMailboxIntent::ResolverUpdate(intent) = request
        .decode_intent()
        .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?
    else {
        return Err(MailboxProtocolServiceError::InvalidRequest);
    };
    let command = &request.command.unsigned;
    if command.operation != MailboxOperation::RESOLVER_UPDATE
        || command.account_id != card.unsigned.account_id
        || command.manifest_id != card.unsigned.manifest_id
        || command.mailbox_inbox_id != card.unsigned.mailbox_inbox_id
        || intent.hub_card_hash
            != derive_mailbox_payload_hash(
                &encode_canonical_body(card)
                    .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?,
            )
    {
        return Err(MailboxProtocolServiceError::InvalidRequest);
    }
    Ok(intent.authority)
}

struct ResolverGovernancePageReader {
    request_id: MailboxRequestId,
    account_id: hub_core::ids::AccountId,
    manifest_id: hub_core::ids::ManifestId,
    manifest_generation: u32,
    evidence_set_hash: hub_core::ids::HubCardGovernanceBootstrapEvidenceSetHash,
    operation_count: u32,
    aggregate_closure_byte_count: u32,
    governance_heads: hub_core::governance::GovernanceRefs,
    page_index: u32,
    records: usize,
    closure_bytes: usize,
    session_bytes: usize,
    prior_cursor: Option<hub_core::ids::GovernanceOpId>,
    complete: bool,
}

impl ResolverGovernancePageReader {
    fn new(
        request: &MailboxAuthorizedRequest,
        card: &HubCard,
        authority: &MailboxResolverAuthority,
    ) -> Result<Self, MailboxProtocolServiceError> {
        let committed = resolver_update_authority(request, card)?;
        if committed != *authority {
            return Err(MailboxProtocolServiceError::InvalidRequest);
        }
        let MailboxResolverAuthority::PagedClosure {
            evidence_set_hash,
            operation_count,
            aggregate_closure_byte_count,
            target_governance_heads,
        } = authority
        else {
            return Err(MailboxProtocolServiceError::InvalidRequest);
        };
        let session_bytes = reserve_resolver_session_bytes(
            resolver_frame_bytes(request)?,
            resolver_frame_bytes(card)?,
        )?;
        Ok(Self {
            request_id: request.command.unsigned.request_id,
            account_id: request.command.unsigned.account_id,
            manifest_id: card.unsigned.manifest_id,
            manifest_generation: card.unsigned.manifest_generation,
            evidence_set_hash: *evidence_set_hash,
            operation_count: *operation_count,
            aggregate_closure_byte_count: *aggregate_closure_byte_count,
            governance_heads: target_governance_heads.clone(),
            page_index: 0,
            records: 0,
            closure_bytes: 0,
            session_bytes,
            prior_cursor: None,
            complete: false,
        })
    }

    fn accept(
        &mut self,
        page: &MailboxResolverGovernancePage,
    ) -> Result<bool, MailboxProtocolServiceError> {
        if self.complete {
            return Err(MailboxProtocolServiceError::InvalidRequest);
        }
        page.validate_shape()
            .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?;
        if page.request_id != self.request_id
            || page.account_id != self.account_id
            || page.target_manifest_id != self.manifest_id
            || page.target_manifest_generation != self.manifest_generation
            || page.target_governance_heads != self.governance_heads
            || page.operation_count != self.operation_count
            || page.aggregate_closure_byte_count != self.aggregate_closure_byte_count
            || page.evidence_set_hash != self.evidence_set_hash
            || page.page_index != self.page_index
        {
            return Err(MailboxProtocolServiceError::InvalidRequest);
        }
        let first = page
            .envelopes
            .as_slice()
            .first()
            .expect("validated resolver page is non-empty")
            .unsigned
            .governance_op_id;
        if self.prior_cursor.is_some_and(|cursor| cursor >= first) {
            return Err(MailboxProtocolServiceError::InvalidRequest);
        }
        let records = self
            .records
            .checked_add(page.envelopes.len())
            .filter(|count| *count <= self.operation_count as usize)
            .ok_or(MailboxProtocolServiceError::InvalidRequest)?;
        let closure_bytes = reserve_resolver_closure_bytes(
            self.closure_bytes,
            page,
            self.aggregate_closure_byte_count as usize,
        )?;
        let session_bytes =
            reserve_resolver_session_bytes(self.session_bytes, resolver_frame_bytes(page)?)?;
        let exact_claims = records == self.operation_count as usize
            && closure_bytes == self.aggregate_closure_byte_count as usize;
        if page.complete != exact_claims {
            return Err(MailboxProtocolServiceError::InvalidRequest);
        }

        self.page_index = self
            .page_index
            .checked_add(1)
            .ok_or(MailboxProtocolServiceError::InvalidRequest)?;
        self.records = records;
        self.closure_bytes = closure_bytes;
        self.session_bytes = session_bytes;
        self.prior_cursor = page.next_cursor;
        self.complete = page.complete;
        Ok(self.complete)
    }
}

fn resolver_frame_bytes<T: hub_core::codec::CanonicalBody>(
    body: &T,
) -> Result<usize, MailboxProtocolServiceError> {
    FRAME_HEADER_LEN
        .checked_add(
            encode_canonical_body(body)
                .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?
                .len(),
        )
        .ok_or(MailboxProtocolServiceError::InvalidRequest)
}

fn reserve_resolver_closure_bytes(
    current: usize,
    page: &MailboxResolverGovernancePage,
    claimed: usize,
) -> Result<usize, MailboxProtocolServiceError> {
    page.envelopes
        .as_slice()
        .iter()
        .try_fold(current, |total, envelope| {
            total
                .checked_add(
                    encode_canonical_body(envelope)
                        .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?
                        .len(),
                )
                .filter(|next| *next <= claimed)
                .ok_or(MailboxProtocolServiceError::InvalidRequest)
        })
}

fn reserve_resolver_session_bytes(
    current: usize,
    additional: usize,
) -> Result<usize, MailboxProtocolServiceError> {
    current
        .checked_add(additional)
        .filter(|total| *total <= MAX_MAILBOX_RESOLVER_GOVERNANCE_SESSION_BYTES)
        .ok_or(MailboxProtocolServiceError::InvalidRequest)
}

async fn write_response(
    stream: &mut crate::HubBiStream,
    response: &MailboxProtocolResponse,
    limits: ProtocolLimits,
) -> Result<(), AcceptError> {
    match response {
        MailboxProtocolResponse::Resolve {
            request_id,
            response,
            card,
            route,
        } => {
            write_record(
                stream,
                &MailboxRecord::from_selected(
                    MailboxRecordRole::RESPONSE,
                    MailboxOperation::RESOLVE,
                    *request_id,
                    response,
                )
                .map_err(AcceptError::from_err)?,
                limits,
            )
            .await?;
            if let Some(card) = card {
                write_wire_body(stream.send_mut(), card.as_ref(), limits.frame_write_timeout)
                    .await
                    .map_err(AcceptError::from_err)?;
            }
            if let Some(route) = route {
                write_wire_body(
                    stream.send_mut(),
                    route.as_ref(),
                    limits.frame_write_timeout,
                )
                .await
                .map_err(AcceptError::from_err)?;
            }
        }
        MailboxProtocolResponse::Outcome {
            operation,
            request_id,
            response,
        } => {
            write_record(
                stream,
                &MailboxRecord::from_selected(
                    MailboxRecordRole::RESPONSE,
                    *operation,
                    *request_id,
                    response,
                )
                .map_err(AcceptError::from_err)?,
                limits,
            )
            .await?;
        }
        MailboxProtocolResponse::Fetch {
            request_id,
            items,
            space_items,
            complete,
        } => {
            let mut response_bytes = 0;
            for item in items.as_slice() {
                response_bytes = reserve_fetch_response_bytes(response_bytes, *request_id, item)
                    .map_err(AcceptError::from_err)?;
            }
            for item in space_items.as_slice() {
                response_bytes =
                    reserve_space_fetch_response_bytes(response_bytes, *request_id, item)
                        .map_err(AcceptError::from_err)?;
            }
            let _ = reserve_fetch_complete_response_bytes(response_bytes, *request_id, complete)
                .map_err(AcceptError::from_err)?;
            for item in items.as_slice() {
                write_record(
                    stream,
                    &MailboxRecord::from_selected(
                        MailboxRecordRole::ITEM,
                        MailboxOperation::FETCH,
                        *request_id,
                        &item.header,
                    )
                    .map_err(AcceptError::from_err)?,
                    limits,
                )
                .await?;
                match &item.item {
                    MailboxItemFrame::Packet(packet) => {
                        write_wire_body(stream.send_mut(), packet, limits.frame_write_timeout)
                            .await
                            .map_err(AcceptError::from_err)?;
                    }
                    MailboxItemFrame::Receipt(receipt) => {
                        write_wire_body(stream.send_mut(), receipt, limits.frame_write_timeout)
                            .await
                            .map_err(AcceptError::from_err)?;
                    }
                }
                let mut authority =
                    OutboundArtifactAuthority::new(&item.header.authority.carrier, &item.authority)
                        .map_err(AcceptError::from_err)?;
                while let Some(page) = authority.next_page().map_err(AcceptError::from_err)? {
                    write_wire_body(stream.send_mut(), &page, limits.frame_write_timeout)
                        .await
                        .map_err(AcceptError::from_err)?;
                }
            }
            for item in space_items.as_slice() {
                write_record(
                    stream,
                    &MailboxRecord::from_selected(
                        MailboxRecordRole::ITEM,
                        MailboxOperation::FETCH,
                        *request_id,
                        item,
                    )
                    .map_err(AcceptError::from_err)?,
                    limits,
                )
                .await?;
            }
            write_record(
                stream,
                &MailboxRecord::from_selected(
                    MailboxRecordRole::COMPLETE,
                    MailboxOperation::FETCH,
                    *request_id,
                    complete,
                )
                .map_err(AcceptError::from_err)?,
                limits,
            )
            .await?;
        }
        MailboxProtocolResponse::SpaceSubmit {
            request_id,
            response,
        } => {
            write_response_record(
                stream,
                MailboxOperation::SPACE_SUBMIT,
                *request_id,
                response,
                limits,
            )
            .await?;
        }
        MailboxProtocolResponse::SpaceBody {
            request_id,
            response,
        } => {
            write_response_record(
                stream,
                MailboxOperation::SPACE_BODY,
                *request_id,
                response.as_ref(),
                limits,
            )
            .await?;
        }
        MailboxProtocolResponse::SpaceCancel {
            request_id,
            response,
        } => {
            write_response_record(
                stream,
                MailboxOperation::SPACE_CANCEL,
                *request_id,
                response,
                limits,
            )
            .await?;
        }
    }
    Ok(())
}

async fn write_response_record<T: hub_core::codec::CanonicalBody>(
    stream: &mut crate::HubBiStream,
    operation: MailboxOperation,
    request_id: MailboxRequestId,
    response: &T,
    limits: ProtocolLimits,
) -> Result<(), AcceptError> {
    write_record(
        stream,
        &MailboxRecord::from_selected(MailboxRecordRole::RESPONSE, operation, request_id, response)
            .map_err(AcceptError::from_err)?,
        limits,
    )
    .await
}

async fn write_record(
    stream: &mut crate::HubBiStream,
    record: &MailboxRecord,
    limits: ProtocolLimits,
) -> Result<(), AcceptError> {
    let carrier = MailboxCommand::from_record(record).map_err(AcceptError::from_err)?;
    write_wire_body(stream.send_mut(), &carrier, limits.frame_write_timeout)
        .await
        .map_err(AcceptError::from_err)
}

#[derive(Clone, Copy)]
enum ResponseExpectation {
    Resolve(MailboxRequestId, MailboxResolveRequest),
    Fetch(MailboxRequestId, u16),
    Outcome(MailboxOperation, MailboxRequestId),
    /// A Space submit's answer, which accounts for each of its submissions.
    SpaceSubmit(MailboxRequestId, usize),
    SpaceBody(MailboxRequestId),
    SpaceCancel(MailboxRequestId),
}

impl ResponseExpectation {
    fn from_request(request: &MailboxProtocolRequest) -> Result<Self, MailboxProtocolServiceError> {
        Ok(match request {
            MailboxProtocolRequest::Resolve {
                request_id,
                request,
            } => Self::Resolve(*request_id, *request),
            MailboxProtocolRequest::Authorized {
                request_id,
                operation: MailboxOperation::FETCH,
                request,
                ..
            } => {
                let DecodedMailboxIntent::Fetch(intent) = request
                    .decode_intent()
                    .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?
                else {
                    return Err(MailboxProtocolServiceError::InvalidRequest);
                };
                Self::Fetch(*request_id, intent.max_items)
            }
            MailboxProtocolRequest::Authorized {
                request_id,
                operation: MailboxOperation::SPACE_BODY,
                ..
            } => Self::SpaceBody(*request_id),
            MailboxProtocolRequest::SpaceSubmit {
                request_id,
                request,
                ..
            } => Self::SpaceSubmit(*request_id, request.unsigned.submissions.len()),
            MailboxProtocolRequest::SpaceCancel { request_id, .. } => {
                Self::SpaceCancel(*request_id)
            }
            _ => Self::Outcome(request.operation(), request.request_id()),
        })
    }

    const fn request_id(self) -> MailboxRequestId {
        match self {
            Self::Resolve(request_id, _)
            | Self::Fetch(request_id, _)
            | Self::Outcome(_, request_id)
            | Self::SpaceSubmit(request_id, _)
            | Self::SpaceBody(request_id)
            | Self::SpaceCancel(request_id) => request_id,
        }
    }
}

fn validate_response(
    expectation: ResponseExpectation,
    response: &MailboxProtocolResponse,
) -> Result<(), MailboxProtocolServiceError> {
    if expectation.request_id() != response.request_id() {
        return Err(MailboxProtocolServiceError::InvalidResponse);
    }
    match (expectation, response) {
        (
            ResponseExpectation::Resolve(_, request),
            MailboxProtocolResponse::Resolve {
                response,
                card,
                route,
                ..
            },
        ) => {
            response
                .validate_shape()
                .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
            let found = response.outcome == MailboxOutcome::FOUND;
            let expected_route =
                found && request.query_kind() == MailboxResolveQueryKind::EXACT_DEVICE;
            if found != card.is_some() || expected_route != route.is_some() {
                return Err(MailboxProtocolServiceError::InvalidResponse);
            }
            if let Some(card) = card {
                if card.unsigned.friend_submission_secret != request.friend_submission_secret() {
                    return Err(MailboxProtocolServiceError::InvalidResponse);
                }
                match response.manifest_proof.as_ref() {
                    Some(proof) => {
                        let proof =
                            decode_canonical_body::<ManifestGovernanceProof>(proof.as_slice())
                                .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
                        if card.unsigned.account_id != proof.manifest.id_body.account_id
                            || card.unsigned.manifest_id != proof.manifest.manifest_id
                            || card.unsigned.manifest_generation
                                != proof.manifest.id_body.generation
                            || card.unsigned.mailbox_inbox_id
                                != proof.manifest.id_body.mailbox_inbox_id
                        {
                            return Err(MailboxProtocolServiceError::InvalidResponse);
                        }
                    }
                    None if card.unsigned.inline_manifest_proof.is_none() => {}
                    None => return Err(MailboxProtocolServiceError::InvalidResponse),
                }
            }
            if let Some(route) = route {
                let Some((device_id, device_generation)) = request.exact_selector() else {
                    return Err(MailboxProtocolServiceError::InvalidResponse);
                };
                if route.validate_shape().is_err()
                    || route.unsigned.device_id != device_id
                    || route.unsigned.device_generation != device_generation
                    || card
                        .as_ref()
                        .is_none_or(|card| route.unsigned.account_id != card.unsigned.account_id)
                {
                    return Err(MailboxProtocolServiceError::InvalidResponse);
                }
            }
        }
        (
            ResponseExpectation::Fetch(_, max_items),
            MailboxProtocolResponse::Fetch {
                items,
                space_items,
                complete,
                ..
            },
        ) => validate_fetch(
            items.as_slice(),
            space_items.as_slice(),
            complete,
            max_items,
        )?,
        (
            ResponseExpectation::Outcome(expected_operation, _),
            MailboxProtocolResponse::Outcome {
                operation,
                response,
                ..
            },
        ) if expected_operation == *operation
            && !matches!(
                *operation,
                MailboxOperation::RESOLVE | MailboxOperation::FETCH
            ) =>
        {
            response
                .validate_shape()
                .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
        }
        (
            ResponseExpectation::SpaceSubmit(_, submissions),
            MailboxProtocolResponse::SpaceSubmit { response, .. },
        ) => {
            response
                .validate_shape()
                .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
            if response.outcome == MailboxOutcome::ACCEPTED && response.entries.len() != submissions
            {
                return Err(MailboxProtocolServiceError::InvalidResponse);
            }
        }
        (
            ResponseExpectation::SpaceBody(_),
            MailboxProtocolResponse::SpaceBody { response, .. },
        ) => {
            response
                .validate_shape()
                .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
        }
        (
            ResponseExpectation::SpaceCancel(_),
            MailboxProtocolResponse::SpaceCancel { response, .. },
        ) => {
            response
                .validate_shape()
                .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
        }
        _ => return Err(MailboxProtocolServiceError::InvalidResponse),
    }
    Ok(())
}

fn validate_fetch(
    items: &[MailboxFetchFrame],
    space_items: &[SpaceMailboxFetchItem],
    complete: &MailboxFetchComplete,
    max_items: u16,
) -> Result<(), MailboxProtocolServiceError> {
    validate_fetch_metadata(
        items.iter().map(|item| &item.header),
        space_items,
        complete,
        max_items,
    )?;
    let mut response_bytes = 0_usize;
    for item in items {
        if item.header.item_kind != item.item.kind()
            || item.header.item_id != item.item.item_id()?
            || validate_item_authority(&item.header.authority, &item.item).is_err()
        {
            return Err(MailboxProtocolServiceError::InvalidResponse);
        }
        response_bytes = reserve_fetch_response_bytes(
            response_bytes,
            MailboxRequestId::from_bytes([0; 16]),
            item,
        )?;
    }
    for item in space_items {
        response_bytes = reserve_space_fetch_response_bytes(
            response_bytes,
            MailboxRequestId::from_bytes([0; 16]),
            item,
        )?;
    }
    let _ = reserve_fetch_complete_response_bytes(
        response_bytes,
        MailboxRequestId::from_bytes([0; 16]),
        complete,
    )?;
    Ok(())
}

/// Direct and Space items together fill the fetch's item count and share its
/// one lease, lease expiry and item id space.
fn validate_fetch_metadata<'a>(
    items: impl ExactSizeIterator<Item = &'a MailboxFetchItem>,
    space_items: &[SpaceMailboxFetchItem],
    complete: &MailboxFetchComplete,
    max_items: u16,
) -> Result<(), MailboxProtocolServiceError> {
    complete
        .validate_shape()
        .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
    let item_count = items.len().saturating_add(space_items.len());
    if usize::from(complete.item_count) != item_count || complete.item_count > max_items {
        return Err(MailboxProtocolServiceError::InvalidResponse);
    }
    let mut leased = Vec::with_capacity(item_count);
    for item in items {
        item.validate_shape()
            .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
        leased.push((item.lease_id, item.lease_expires_at_ms, item.item_id));
    }
    for item in space_items {
        item.validate_shape()
            .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
        leased.push((item.lease_id, item.lease_expires_at_ms, item.item_id));
    }
    let expected_expiry = leased.first().map(|(_, expires_at_ms, _)| *expires_at_ms);
    let mut item_ids = BTreeSet::new();
    for (lease_id, expires_at_ms, item_id) in leased {
        if Some(lease_id) != complete.lease_id
            || Some(expires_at_ms) != expected_expiry
            || !item_ids.insert(item_id)
        {
            return Err(MailboxProtocolServiceError::InvalidResponse);
        }
    }
    Ok(())
}

pub fn reserve_fetch_response_bytes(
    current: usize,
    request_id: MailboxRequestId,
    frame: &MailboxFetchFrame,
) -> Result<usize, MailboxProtocolServiceError> {
    let item = match &frame.item {
        MailboxItemFrame::Packet(packet) => MailboxFetchItemBody::Packet(packet),
        MailboxItemFrame::Receipt(receipt) => MailboxFetchItemBody::Receipt(receipt),
    };
    reserve_fetch_response_components(current, request_id, &frame.header, item, &frame.authority)
}

pub fn reserve_fetch_response_components(
    current: usize,
    request_id: MailboxRequestId,
    header: &MailboxFetchItem,
    item: MailboxFetchItemBody<'_>,
    authority: &ArtifactAuthorityPagePlan,
) -> Result<usize, MailboxProtocolServiceError> {
    let record = MailboxRecord::from_selected(
        MailboxRecordRole::ITEM,
        MailboxOperation::FETCH,
        request_id,
        header,
    )
    .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
    let carrier = MailboxCommand::from_record(&record)
        .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
    let header_bytes = wire_body_bytes(&carrier)?;
    let item_bytes = match item {
        MailboxFetchItemBody::Packet(packet) => wire_body_bytes(packet)?,
        MailboxFetchItemBody::Receipt(receipt) => wire_body_bytes(receipt)?,
    };
    let page_bytes = usize::try_from(
        OutboundArtifactAuthority::new(&header.authority.carrier, authority)?.exact_framed_bytes(),
    )
    .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
    current
        .checked_add(header_bytes)
        .and_then(|total| total.checked_add(item_bytes))
        .and_then(|total| total.checked_add(page_bytes))
        .filter(|total| *total <= MAX_MAILBOX_FETCH_RESPONSE_BYTES)
        .ok_or(MailboxProtocolServiceError::InvalidResponse)
}

/// Adds one Space fetch item's framed `ITEM` record to `current`; nothing
/// follows it on the stream.
pub fn reserve_space_fetch_response_bytes(
    current: usize,
    request_id: MailboxRequestId,
    item: &SpaceMailboxFetchItem,
) -> Result<usize, MailboxProtocolServiceError> {
    let record = MailboxRecord::from_selected(
        MailboxRecordRole::ITEM,
        MailboxOperation::FETCH,
        request_id,
        item,
    )
    .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
    let carrier = MailboxCommand::from_record(&record)
        .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
    current
        .checked_add(wire_body_bytes(&carrier)?)
        .filter(|total| *total <= MAX_MAILBOX_FETCH_RESPONSE_BYTES)
        .ok_or(MailboxProtocolServiceError::InvalidResponse)
}

pub fn reserve_fetch_complete_response_bytes(
    current: usize,
    request_id: MailboxRequestId,
    complete: &MailboxFetchComplete,
) -> Result<usize, MailboxProtocolServiceError> {
    let record = MailboxRecord::from_selected(
        MailboxRecordRole::COMPLETE,
        MailboxOperation::FETCH,
        request_id,
        complete,
    )
    .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
    let carrier = MailboxCommand::from_record(&record)
        .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
    current
        .checked_add(wire_body_bytes(&carrier)?)
        .filter(|total| *total <= MAX_MAILBOX_FETCH_RESPONSE_BYTES)
        .ok_or(MailboxProtocolServiceError::InvalidResponse)
}

fn wire_body_bytes<T: hub_core::codec::CanonicalBody>(
    body: &T,
) -> Result<usize, MailboxProtocolServiceError> {
    FRAME_HEADER_LEN
        .checked_add(
            encode_canonical_body(body)
                .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?
                .len(),
        )
        .ok_or(MailboxProtocolServiceError::InvalidResponse)
}

fn mailbox_deadline_policy() -> AuthorityExchangePolicy {
    crate::resources::artifact_authority_exchange_policy()
}

#[derive(Debug, thiserror::Error)]
pub enum MailboxProtocolServiceError {
    #[error("mailbox protocol request is invalid")]
    InvalidRequest,
    #[error("mailbox protocol service returned an invalid response")]
    InvalidResponse,
    #[error("mailbox protocol application rejected the request: {0}")]
    Rejected(&'static str),
}

impl From<FrameIoError> for MailboxProtocolServiceError {
    fn from(_: FrameIoError) -> Self {
        Self::InvalidRequest
    }
}

impl From<HubStreamError> for MailboxProtocolServiceError {
    fn from(_: HubStreamError) -> Self {
        Self::InvalidRequest
    }
}

#[cfg(test)]
mod resolver_governance_tests {
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        codec::encode_canonical_body,
        governance::{
            DeviceRevokedPayload, GovernanceOpIdBody, GovernanceRefs, RootGovernanceEnvelope,
            RootGovernanceUnsigned, derive_governance_op_id,
        },
        hub_card::{HubCard, HubCardUnsigned},
        hub_card_governance_bootstrap::{
            derive_hub_card_governance_bootstrap_aggregate_closure_byte_count,
            derive_hub_card_governance_bootstrap_evidence_set_hash,
        },
        ids::{
            AccountId, DeviceId, GovernanceOpId, HubCardGovernanceBootstrapEvidenceSetHash,
            IrohEndpointId, MailboxInboxId, MailboxRequestId, ManifestId,
        },
        mailbox::{
            MailboxAuthorizedRequest, MailboxDeviceCommand, MailboxDeviceCommandUnsigned,
            MailboxFetchComplete, MailboxFetchIntent, MailboxResolverAuthority,
            MailboxResolverGovernancePage, MailboxResolverGovernancePageEnvelopes,
            MailboxResolverUpdateIntent, derive_mailbox_payload_hash,
        },
        manifest::{DirectAddresses, RelayUrls},
        wire::{
            Ed25519PublicKey, Ed25519Signature, FriendSubmissionSecret, GovernanceActionKind,
            MailboxOperation, WireVersion,
        },
    };

    use super::{
        ResolverGovernancePageReader, resolver_frame_bytes, validate_resolver_update_pages,
    };
    use crate::{
        EndpointConfig, EndpointMode, HandshakeAdmissionPolicy, HubConnectionEvents, HubDialer,
        HubProtocol, HubRouterBuilder, IrohSecretKey, MailboxClient, MailboxPeer,
        MailboxProtocolHandler, MailboxProtocolRequest, MailboxProtocolResponse,
        MailboxProtocolService, MailboxProtocolServiceError, ProtocolLimits,
    };

    const ACCOUNT: AccountId = AccountId::from_bytes([1; 32]);
    const DEVICE: DeviceId = DeviceId::from_bytes([2; 32]);
    const MANIFEST: ManifestId = ManifestId::from_bytes([3; 32]);
    const ENDPOINT: IrohEndpointId = IrohEndpointId::from_bytes([4; 32]);
    const INBOX: MailboxInboxId = MailboxInboxId::from_bytes([5; 32]);
    const REQUEST: MailboxRequestId = MailboxRequestId::from_bytes([6; 16]);

    fn envelope(marker: u8, parents: Vec<GovernanceOpId>, height: u64) -> RootGovernanceEnvelope {
        let payload = DeviceRevokedPayload {
            version: WireVersion::new(),
            device_id: DeviceId::from_bytes([marker; 32]),
            device_generation: 1,
            frozen_seq: 0,
            frozen_head: None,
        };
        let id_body = GovernanceOpIdBody {
            version: WireVersion::new(),
            account_id: ACCOUNT,
            parents: BoundedVec::new(parents).unwrap(),
            logical_height: height,
            action_kind: GovernanceActionKind::REVOKE,
            action_schema_version: 1,
            action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        RootGovernanceEnvelope {
            version: WireVersion::new(),
            unsigned: RootGovernanceUnsigned {
                version: WireVersion::new(),
                governance_op_id: derive_governance_op_id(&id_body).unwrap(),
                id_body,
            },
            root_signature: Ed25519Signature::from_bytes([marker.wrapping_add(60); 64]),
        }
    }

    fn proofless_card() -> HubCard {
        HubCard {
            version: WireVersion::new(),
            unsigned: HubCardUnsigned {
                version: WireVersion::new(),
                account_id: ACCOUNT,
                rotation_epoch: 1,
                signer_device_id: DEVICE,
                signer_device_generation: 1,
                signer_public_key: Ed25519PublicKey::from_bytes([41; 32]),
                iroh_endpoint_id: ENDPOINT,
                route: None,
                manifest_id: MANIFEST,
                manifest_generation: 2,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([42; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: INBOX,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([43; 16]),
            },
            device_signature: Ed25519Signature::from_bytes([44; 64]),
        }
    }

    fn command(payload: &[u8]) -> MailboxDeviceCommand {
        MailboxDeviceCommand {
            version: WireVersion::new(),
            unsigned: MailboxDeviceCommandUnsigned {
                version: WireVersion::new(),
                operation: MailboxOperation::RESOLVER_UPDATE,
                request_id: REQUEST,
                account_id: ACCOUNT,
                device_id: DEVICE,
                device_generation: 1,
                manifest_id: MANIFEST,
                client_endpoint_id: ENDPOINT,
                mailbox_inbox_id: INBOX,
                issued_at_ms: 1_000,
                expires_at_ms: 2_000,
                payload_hash: derive_mailbox_payload_hash(payload),
            },
            device_signature: Ed25519Signature::from_bytes([45; 64]),
        }
    }

    fn fixture() -> (
        MailboxAuthorizedRequest,
        HubCard,
        Vec<MailboxResolverGovernancePage>,
    ) {
        let card = proofless_card();
        let first = envelope(10, Vec::new(), 0);
        let second = envelope(11, vec![first.unsigned.governance_op_id], 1);
        let mut envelopes = vec![first, second];
        envelopes.sort_by_key(|value| value.unsigned.governance_op_id);
        let heads = GovernanceRefs::new(vec![envelopes[1].unsigned.governance_op_id]).unwrap();
        let evidence_set_hash =
            derive_hub_card_governance_bootstrap_evidence_set_hash(ACCOUNT, &envelopes).unwrap();
        let aggregate_closure_byte_count =
            derive_hub_card_governance_bootstrap_aggregate_closure_byte_count(&envelopes).unwrap();
        let intent = MailboxResolverUpdateIntent {
            version: WireVersion::new(),
            hub_card_hash: derive_mailbox_payload_hash(&encode_canonical_body(&card).unwrap()),
            authority: MailboxResolverAuthority::PagedClosure {
                evidence_set_hash,
                operation_count: envelopes.len() as u32,
                aggregate_closure_byte_count,
                target_governance_heads: heads.clone(),
            },
        };
        let payload = encode_canonical_body(&intent).unwrap();
        let request =
            MailboxAuthorizedRequest::new_without_manifest_proof(command(&payload), &intent)
                .unwrap();
        let pages = envelopes
            .into_iter()
            .enumerate()
            .map(|(index, envelope)| {
                let complete = index == 1;
                MailboxResolverGovernancePage {
                    version: WireVersion::new(),
                    request_id: REQUEST,
                    account_id: ACCOUNT,
                    target_manifest_id: MANIFEST,
                    target_manifest_generation: 2,
                    target_governance_heads: heads.clone(),
                    operation_count: 2,
                    aggregate_closure_byte_count,
                    evidence_set_hash,
                    page_index: index as u32,
                    next_cursor: (!complete).then_some(envelope.unsigned.governance_op_id),
                    envelopes: MailboxResolverGovernancePageEnvelopes::new(vec![envelope]).unwrap(),
                    complete,
                }
            })
            .collect();
        (request, card, pages)
    }

    #[test]
    fn paged_resolver_update_pages_validate_against_signed_commitment() {
        let (request, card, pages) = fixture();
        validate_resolver_update_pages(&request, &card, &pages).unwrap();
    }

    #[test]
    fn paged_resolver_update_rejects_reorder_missing_and_commitment_mismatch() {
        let (request, card, pages) = fixture();

        let mut reordered = pages.clone();
        reordered.swap(0, 1);
        assert!(validate_resolver_update_pages(&request, &card, &reordered).is_err());

        assert!(validate_resolver_update_pages(&request, &card, &pages[..1]).is_err());

        let mut tampered = pages.clone();
        tampered[0].evidence_set_hash =
            HubCardGovernanceBootstrapEvidenceSetHash::from_bytes([99; 32]);
        tampered[1].evidence_set_hash =
            HubCardGovernanceBootstrapEvidenceSetHash::from_bytes([99; 32]);
        assert!(validate_resolver_update_pages(&request, &card, &tampered).is_err());

        assert!(validate_resolver_update_pages(&request, &card, &[]).is_err());
    }

    #[test]
    fn resolver_reader_rejects_bad_selector_before_progress() {
        let (request, card, mut pages) = fixture();
        let hub_core::mailbox::DecodedMailboxIntent::ResolverUpdate(intent) =
            request.decode_intent().unwrap()
        else {
            panic!("expected resolver update intent");
        };
        let mut reader =
            ResolverGovernancePageReader::new(&request, &card, &intent.authority).unwrap();
        pages[0].request_id = MailboxRequestId::from_bytes([99; 16]);

        assert!(reader.accept(&pages.remove(0)).is_err());
        assert_eq!(reader.records, 0);
        assert_eq!(reader.closure_bytes, 0);
        assert_eq!(
            reader.session_bytes,
            resolver_frame_bytes(&request).unwrap() + resolver_frame_bytes(&card).unwrap()
        );
    }

    #[derive(Debug)]
    struct CaptureResolverPages {
        observed: Arc<Mutex<Option<usize>>>,
    }

    impl MailboxProtocolService for CaptureResolverPages {
        async fn handle(
            &self,
            _peer: MailboxPeer,
            request: MailboxProtocolRequest,
        ) -> Result<MailboxProtocolResponse, MailboxProtocolServiceError> {
            let MailboxProtocolRequest::ResolverUpdate {
                request_id, pages, ..
            } = request
            else {
                return Err(MailboxProtocolServiceError::Rejected("wrong request"));
            };
            *self.observed.lock().unwrap() = Some(pages.len());
            Ok(MailboxProtocolResponse::Outcome {
                operation: MailboxOperation::RESOLVER_UPDATE,
                request_id,
                response: hub_core::mailbox::MailboxOutcomeResponse {
                    version: WireVersion::new(),
                    outcome: hub_core::wire::MailboxOutcome::ACCEPTED,
                },
            })
        }
    }

    #[tokio::test]
    async fn paged_resolver_update_round_trips_over_mailbox_protocol() {
        let (request, card, pages) = fixture();
        let server = EndpointConfig::new(
            IrohSecretKey::from_bytes(&[70; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let observed = Arc::new(Mutex::new(None));
        let router = HubRouterBuilder::new(server)
            .accept_handler(
                HubProtocol::Mailbox,
                MailboxProtocolHandler::new(CaptureResolverPages {
                    observed: Arc::clone(&observed),
                }),
            )
            .unwrap()
            .spawn()
            .unwrap();
        let client = EndpointConfig::new(
            IrohSecretKey::from_bytes(&[71; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();

        let outcome = MailboxClient::new()
            .resolver_update_with_governance(
                &client,
                router.endpoint().addr(),
                &request,
                &card,
                &pages,
            )
            .await
            .unwrap();
        assert_eq!(outcome.outcome, hub_core::wire::MailboxOutcome::ACCEPTED);
        assert_eq!(*observed.lock().unwrap(), Some(2));

        client.close().await;
        router.shutdown().await.unwrap();
    }

    #[derive(Debug)]
    struct DelayedResponseService {
        delay: Duration,
    }

    impl MailboxProtocolService for DelayedResponseService {
        async fn handle(
            &self,
            _peer: MailboxPeer,
            request: MailboxProtocolRequest,
        ) -> Result<MailboxProtocolResponse, MailboxProtocolServiceError> {
            tokio::time::sleep(self.delay).await;
            let request_id = request.request_id();
            match request {
                MailboxProtocolRequest::ResolverUpdate { .. } => {
                    Ok(MailboxProtocolResponse::Outcome {
                        operation: MailboxOperation::RESOLVER_UPDATE,
                        request_id,
                        response: hub_core::mailbox::MailboxOutcomeResponse {
                            version: WireVersion::new(),
                            outcome: hub_core::wire::MailboxOutcome::ACCEPTED,
                        },
                    })
                }
                MailboxProtocolRequest::Authorized {
                    operation: MailboxOperation::FETCH,
                    ..
                } => Ok(MailboxProtocolResponse::Fetch {
                    request_id,
                    items: BoundedVec::new(Vec::new()).unwrap(),
                    space_items: BoundedVec::new(Vec::new()).unwrap(),
                    complete: MailboxFetchComplete {
                        version: WireVersion::new(),
                        outcome: hub_core::wire::MailboxOutcome::ACCEPTED,
                        lease_id: None,
                        item_count: 0,
                    },
                }),
                _ => Err(MailboxProtocolServiceError::Rejected("wrong request")),
            }
        }
    }

    fn fetch_request() -> MailboxAuthorizedRequest {
        let intent = MailboxFetchIntent {
            version: WireVersion::new(),
            max_items: 16,
            lease_duration_ms: hub_core::mailbox::MAX_MAILBOX_LEASE_MS,
        };
        let payload = encode_canonical_body(&intent).unwrap();
        let command = MailboxDeviceCommand {
            version: WireVersion::new(),
            unsigned: MailboxDeviceCommandUnsigned {
                version: WireVersion::new(),
                operation: MailboxOperation::FETCH,
                request_id: MailboxRequestId::from_bytes([72; 16]),
                account_id: ACCOUNT,
                device_id: DEVICE,
                device_generation: 1,
                manifest_id: MANIFEST,
                client_endpoint_id: ENDPOINT,
                mailbox_inbox_id: INBOX,
                issued_at_ms: 1_000,
                expires_at_ms: 2_000,
                payload_hash: derive_mailbox_payload_hash(&payload),
            },
            device_signature: Ed25519Signature::from_bytes([73; 64]),
        };
        MailboxAuthorizedRequest::new_without_manifest_proof(command, &intent).unwrap()
    }

    async fn delayed_mailbox_endpoints(
        server_marker: u8,
        client_marker: u8,
    ) -> (iroh::protocol::Router, crate::IrohEndpoint) {
        let server = EndpointConfig::new(
            IrohSecretKey::from_bytes(&[server_marker; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let router = HubRouterBuilder::new(server)
            .accept_handler(
                HubProtocol::Mailbox,
                MailboxProtocolHandler::new(DelayedResponseService {
                    delay: Duration::from_millis(1_200),
                }),
            )
            .unwrap()
            .spawn()
            .unwrap();
        let client = EndpointConfig::new(
            IrohSecretKey::from_bytes(&[client_marker; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        (router, client)
    }

    #[tokio::test]
    async fn outcome_response_can_start_after_legacy_one_second_header_window() {
        let (request, card, pages) = fixture();
        let (router, client) = delayed_mailbox_endpoints(74, 75).await;
        let outcome = MailboxClient::new()
            .resolver_update_with_governance(
                &client,
                router.endpoint().addr(),
                &request,
                &card,
                &pages,
            )
            .await
            .unwrap();
        assert_eq!(outcome.outcome, hub_core::wire::MailboxOutcome::ACCEPTED);
        client.close().await;
        router.shutdown().await.unwrap();
    }

    /// A router configured as the hosted mailbox service configures its own.
    async fn service_mailbox_endpoints(
        server_marker: u8,
        client_marker: u8,
    ) -> (iroh::protocol::Router, crate::IrohEndpoint) {
        let server = EndpointConfig::new(
            IrohSecretKey::from_bytes(&[server_marker; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let router = HubRouterBuilder::new(server)
            .with_handshake_admission(HandshakeAdmissionPolicy::MAILBOX_SERVICE)
            .accept_handler_with_limits(
                HubProtocol::Mailbox,
                MailboxProtocolHandler::new(DelayedResponseService {
                    delay: Duration::ZERO,
                }),
                ProtocolLimits::mailbox_service(),
            )
            .unwrap()
            .spawn()
            .unwrap();
        let client = EndpointConfig::new(
            IrohSecretKey::from_bytes(&[client_marker; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        (router, client)
    }

    #[tokio::test]
    async fn mailbox_requests_reuse_one_connection() {
        let (router, client) = service_mailbox_endpoints(78, 79).await;
        let events = HubConnectionEvents::new();
        let mut established = events.subscribe();
        let mailbox = MailboxClient::with_connection_events(events);
        for _ in 0..5 {
            let response = mailbox
                .fetch(&client, router.endpoint().addr(), &fetch_request())
                .await
                .unwrap();
            assert_eq!(response.complete.item_count, 0);
        }
        let mut handshakes = 0;
        while established.try_recv().is_ok() {
            handshakes += 1;
        }
        assert_eq!(handshakes, 1);
        drop(mailbox);
        client.close().await;
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn stalled_connections_do_not_lock_out_the_next_client() {
        let (router, client) = service_mailbox_endpoints(80, 81).await;
        // Four throwaway endpoints each hold four connections and never send
        // a request: every slot the device defaults would have.
        let mut stalled = Vec::new();
        let mut attackers = Vec::new();
        for marker in 82..86 {
            let attacker = EndpointConfig::new(
                IrohSecretKey::from_bytes(&[marker; 32]),
                EndpointMode::LocalOnly,
            )
            .bind()
            .await
            .unwrap();
            let dialer = HubDialer::new(HubProtocol::Mailbox);
            for _ in 0..4 {
                stalled.push(
                    dialer
                        .connect(&attacker, router.endpoint().addr())
                        .await
                        .unwrap(),
                );
            }
            attackers.push(attacker);
        }
        let response = MailboxClient::new()
            .fetch(&client, router.endpoint().addr(), &fetch_request())
            .await
            .unwrap();
        assert_eq!(response.complete.item_count, 0);
        drop(stalled);
        for attacker in attackers {
            attacker.close().await;
        }
        client.close().await;
        router.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn fetch_response_can_start_after_legacy_one_second_header_window() {
        let (router, client) = delayed_mailbox_endpoints(76, 77).await;
        let response = MailboxClient::new()
            .fetch(&client, router.endpoint().addr(), &fetch_request())
            .await
            .unwrap();
        assert!(response.items.is_empty());
        assert_eq!(response.complete.item_count, 0);
        client.close().await;
        router.shutdown().await.unwrap();
    }
}
