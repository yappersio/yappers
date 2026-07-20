use std::{collections::BTreeSet, fmt, future::Future, net::IpAddr, time::Duration};

use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    control::MailboxCommand,
    hub_card::HubCard,
    ids::{MailboxItemId, MailboxRequestId},
    mailbox::{
        DecodedMailboxIntent, DecodedMailboxRecord, MAX_MAILBOX_FETCH_ITEMS,
        MailboxAuthorizedRequest, MailboxFetchComplete, MailboxFetchItem, MailboxOutcomeResponse,
        MailboxRecord, MailboxResolveRequest, MailboxResolveResponse, MailboxSubmitRequest,
        derive_mailbox_payload_hash, derive_mailbox_receipt_item_id, mailbox_packet_item_id,
    },
    manifest::ManifestGovernanceProof,
    packet::PacketEnvelope,
    receipt::Receipt,
    wire::{
        FriendSubmissionSecret, MailboxItemKind, MailboxOperation, MailboxOutcome,
        MailboxRecordRole,
    },
};
use iroh::protocol::AcceptError;

use crate::{
    AuthenticatedTransportPeer, FrameIoError, HubConnection, HubProtocol, HubProtocolHandler,
    HubStreamError, HubTransportPath, ProtocolLimits, read_wire_body, write_wire_body,
};

mod client;

pub use client::{
    MailboxClient, MailboxClientError, UnverifiedMailboxFetchResult, UnverifiedMailboxResolveResult,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, PartialEq, Eq)]
pub enum MailboxItemFrame {
    Packet(PacketEnvelope),
    Receipt(Receipt),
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

#[derive(Clone, PartialEq, Eq)]
pub enum MailboxProtocolRequest {
    Resolve {
        request_id: MailboxRequestId,
        request: MailboxResolveRequest,
    },
    ResolverUpdate {
        request_id: MailboxRequestId,
        request: Box<MailboxAuthorizedRequest>,
        card: Box<HubCard>,
    },
    Submit {
        request_id: MailboxRequestId,
        request: MailboxSubmitRequest,
        item: Box<MailboxItemFrame>,
    },
    Authorized {
        request_id: MailboxRequestId,
        operation: MailboxOperation,
        request: Box<MailboxAuthorizedRequest>,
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
            | Self::Authorized { request_id, .. } => *request_id,
        }
    }

    #[must_use]
    pub const fn operation(&self) -> MailboxOperation {
        match self {
            Self::Resolve { .. } => MailboxOperation::RESOLVE,
            Self::ResolverUpdate { .. } => MailboxOperation::RESOLVER_UPDATE,
            Self::Submit { .. } => MailboxOperation::SUBMIT,
            Self::Authorized { operation, .. } => *operation,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct MailboxFetchFrame {
    pub header: MailboxFetchItem,
    pub item: MailboxItemFrame,
}

impl fmt::Debug for MailboxFetchFrame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MailboxFetchFrame")
            .field("kind", &self.item.kind())
            .finish_non_exhaustive()
    }
}

pub type MailboxFetchFrames = BoundedVec<MailboxFetchFrame, MAX_MAILBOX_FETCH_ITEMS>;

#[derive(Clone, PartialEq, Eq)]
pub enum MailboxProtocolResponse {
    Resolve {
        request_id: MailboxRequestId,
        response: MailboxResolveResponse,
        card: Option<Box<HubCard>>,
    },
    Outcome {
        operation: MailboxOperation,
        request_id: MailboxRequestId,
        response: MailboxOutcomeResponse,
    },
    Fetch {
        request_id: MailboxRequestId,
        items: MailboxFetchFrames,
        complete: MailboxFetchComplete,
    },
}

impl fmt::Debug for MailboxProtocolResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (operation, outcome, item_count) = match self {
            Self::Resolve { response, .. } => (MailboxOperation::RESOLVE, response.outcome, None),
            Self::Outcome {
                operation,
                response,
                ..
            } => (*operation, response.outcome, None),
            Self::Fetch { complete, .. } => (
                MailboxOperation::FETCH,
                complete.outcome,
                Some(complete.item_count),
            ),
        };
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

#[derive(Debug)]
pub struct MailboxProtocolHandler<S> {
    service: S,
    limits: ProtocolLimits,
}

impl<S> MailboxProtocolHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(HubProtocol::Mailbox),
        }
    }
}

impl<S: MailboxProtocolService> HubProtocolHandler for MailboxProtocolHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(AcceptError::from_err)?;
        let request = read_request(&mut stream, self.limits).await?;
        stream
            .require_request_end(FINISH_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)?;
        let peer = MailboxPeer::from_connection(&connection);
        let expectation =
            ResponseExpectation::from_request(&request).map_err(AcceptError::from_err)?;
        let response = self
            .service
            .handle(peer, request)
            .await
            .map_err(AcceptError::from_err)?;
        validate_response(expectation, &response).map_err(AcceptError::from_err)?;
        write_response(&mut stream, &response, self.limits).await?;
        stream
            .finish_response(FINISH_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)
    }
}

async fn read_request(
    stream: &mut crate::HubBiStream,
    limits: ProtocolLimits,
) -> Result<MailboxProtocolRequest, AcceptError> {
    let carrier: MailboxCommand = read_wire_body(stream.recv_mut(), limits.frame_read_timeout)
        .await
        .map_err(AcceptError::from_err)?;
    let record = carrier.decode_record().map_err(AcceptError::from_err)?;
    let request_id = record.request_id;
    let operation = record.operation;
    match record.decode_payload().map_err(AcceptError::from_err)? {
        DecodedMailboxRecord::ResolveRequest(request) => Ok(MailboxProtocolRequest::Resolve {
            request_id,
            request,
        }),
        DecodedMailboxRecord::SubmitRequest(request) => {
            let item = match request.item_kind {
                MailboxItemKind::PACKET => MailboxItemFrame::Packet(
                    read_wire_body(stream.recv_mut(), limits.frame_read_timeout)
                        .await
                        .map_err(AcceptError::from_err)?,
                ),
                MailboxItemKind::RECEIPT => MailboxItemFrame::Receipt(
                    read_wire_body(stream.recv_mut(), limits.frame_read_timeout)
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
            Ok(MailboxProtocolRequest::Submit {
                request_id,
                request,
                item: Box::new(item),
            })
        }
        DecodedMailboxRecord::AuthorizedRequest(request)
            if operation == MailboxOperation::RESOLVER_UPDATE =>
        {
            let card = read_wire_body(stream.recv_mut(), limits.frame_read_timeout)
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
            Ok(MailboxProtocolRequest::ResolverUpdate {
                request_id,
                request,
                card: Box::new(card),
            })
        }
        DecodedMailboxRecord::AuthorizedRequest(request) => {
            Ok(MailboxProtocolRequest::Authorized {
                request_id,
                operation,
                request,
            })
        }
        _ => Err(AcceptError::from_err(
            MailboxProtocolServiceError::InvalidRequest,
        )),
    }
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
            complete,
        } => {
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
    }
    Ok(())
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
    Resolve(MailboxRequestId, FriendSubmissionSecret),
    Fetch(MailboxRequestId, u16),
    Outcome(MailboxOperation, MailboxRequestId),
}

impl ResponseExpectation {
    fn from_request(request: &MailboxProtocolRequest) -> Result<Self, MailboxProtocolServiceError> {
        Ok(match request {
            MailboxProtocolRequest::Resolve {
                request_id,
                request,
            } => Self::Resolve(*request_id, request.friend_submission_secret),
            MailboxProtocolRequest::Authorized {
                request_id,
                operation: MailboxOperation::FETCH,
                request,
            } => {
                let DecodedMailboxIntent::Fetch(intent) = request
                    .decode_intent()
                    .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?
                else {
                    return Err(MailboxProtocolServiceError::InvalidRequest);
                };
                Self::Fetch(*request_id, intent.max_items)
            }
            _ => Self::Outcome(request.operation(), request.request_id()),
        })
    }

    const fn request_id(self) -> MailboxRequestId {
        match self {
            Self::Resolve(request_id, _)
            | Self::Fetch(request_id, _)
            | Self::Outcome(_, request_id) => request_id,
        }
    }
}

fn validate_response(
    expectation: ResponseExpectation,
    response: &MailboxProtocolResponse,
) -> Result<(), MailboxProtocolServiceError> {
    if expectation.request_id()
        != match response {
            MailboxProtocolResponse::Resolve { request_id, .. }
            | MailboxProtocolResponse::Outcome { request_id, .. }
            | MailboxProtocolResponse::Fetch { request_id, .. } => *request_id,
        }
    {
        return Err(MailboxProtocolServiceError::InvalidResponse);
    }
    match (expectation, response) {
        (
            ResponseExpectation::Resolve(_, expected_secret),
            MailboxProtocolResponse::Resolve { response, card, .. },
        ) => {
            response
                .validate_shape()
                .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
            if (response.outcome == MailboxOutcome::FOUND) != card.is_some() {
                return Err(MailboxProtocolServiceError::InvalidResponse);
            }
            if let Some(card) = card {
                if card.unsigned.friend_submission_secret != expected_secret {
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
        }
        (
            ResponseExpectation::Fetch(_, max_items),
            MailboxProtocolResponse::Fetch {
                items, complete, ..
            },
        ) => validate_fetch(items.as_slice(), complete, max_items)?,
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
        _ => return Err(MailboxProtocolServiceError::InvalidResponse),
    }
    Ok(())
}

fn validate_fetch(
    items: &[MailboxFetchFrame],
    complete: &MailboxFetchComplete,
    max_items: u16,
) -> Result<(), MailboxProtocolServiceError> {
    complete
        .validate_shape()
        .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
    if usize::from(complete.item_count) != items.len() || complete.item_count > max_items {
        return Err(MailboxProtocolServiceError::InvalidResponse);
    }
    let expected_expiry = items.first().map(|item| item.header.lease_expires_at_ms);
    let mut item_ids = BTreeSet::new();
    for item in items {
        item.header
            .validate_shape()
            .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
        if item.header.item_kind != item.item.kind()
            || item.header.item_id != item.item.item_id()?
            || Some(item.header.lease_id) != complete.lease_id
            || Some(item.header.lease_expires_at_ms) != expected_expiry
            || !item_ids.insert(item.header.item_id)
        {
            return Err(MailboxProtocolServiceError::InvalidResponse);
        }
    }
    Ok(())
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
