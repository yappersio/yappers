use std::{collections::BTreeSet, fmt, future::Future, net::IpAddr, time::Duration};

use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    control::MailboxCommandV1,
    hub_card::HubCardV1,
    ids::{MailboxItemId, MailboxRequestId},
    mailbox::{
        DecodedMailboxIntentV1, DecodedMailboxRecordV1, MAX_MAILBOX_FETCH_ITEMS,
        MailboxAuthorizedRequestV1, MailboxFetchCompleteV1, MailboxFetchItemV1,
        MailboxOutcomeResponseV1, MailboxRecordV1, MailboxResolveRequestV1,
        MailboxResolveResponseV1, MailboxSubmitRequestV1, derive_mailbox_payload_hash,
        derive_mailbox_receipt_item_id, mailbox_packet_item_id,
    },
    manifest::ManifestGovernanceProofV1,
    packet::PacketEnvelopeV1,
    receipt::ReceiptV1,
    wire::{
        FriendSubmissionSecretV1, MailboxItemKindV1, MailboxOperationV1, MailboxOutcomeV1,
        MailboxRecordRoleV1,
    },
};
use iroh::protocol::AcceptError;

use crate::{
    AuthenticatedTransportPeer, FrameIoError, HubConnection, HubProtocol, HubProtocolHandler,
    HubStreamError, ProtocolLimits, read_v1_frame, write_v1_frame,
};

mod client;

pub use client::{
    MailboxClientError, MailboxClientV1, UnverifiedMailboxFetchResultV1,
    UnverifiedMailboxResolveResultV1,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, PartialEq, Eq)]
pub enum MailboxItemFrameV1 {
    Packet(PacketEnvelopeV1),
    Receipt(ReceiptV1),
}

impl fmt::Debug for MailboxItemFrameV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MailboxItemFrameV1")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}

impl MailboxItemFrameV1 {
    #[must_use]
    pub const fn kind(&self) -> MailboxItemKindV1 {
        match self {
            Self::Packet(_) => MailboxItemKindV1::PACKET,
            Self::Receipt(_) => MailboxItemKindV1::RECEIPT,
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
pub enum MailboxProtocolRequestV1 {
    Resolve {
        request_id: MailboxRequestId,
        request: MailboxResolveRequestV1,
    },
    ResolverUpdate {
        request_id: MailboxRequestId,
        request: Box<MailboxAuthorizedRequestV1>,
        card: Box<HubCardV1>,
    },
    Submit {
        request_id: MailboxRequestId,
        request: MailboxSubmitRequestV1,
        item: Box<MailboxItemFrameV1>,
    },
    Authorized {
        request_id: MailboxRequestId,
        operation: MailboxOperationV1,
        request: Box<MailboxAuthorizedRequestV1>,
    },
}

impl fmt::Debug for MailboxProtocolRequestV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MailboxProtocolRequestV1")
            .field("operation", &self.operation())
            .finish_non_exhaustive()
    }
}

impl MailboxProtocolRequestV1 {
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
    pub const fn operation(&self) -> MailboxOperationV1 {
        match self {
            Self::Resolve { .. } => MailboxOperationV1::RESOLVE,
            Self::ResolverUpdate { .. } => MailboxOperationV1::RESOLVER_UPDATE,
            Self::Submit { .. } => MailboxOperationV1::SUBMIT,
            Self::Authorized { operation, .. } => *operation,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct MailboxFetchFrameV1 {
    pub header: MailboxFetchItemV1,
    pub item: MailboxItemFrameV1,
}

impl fmt::Debug for MailboxFetchFrameV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MailboxFetchFrameV1")
            .field("kind", &self.item.kind())
            .finish_non_exhaustive()
    }
}

pub type MailboxFetchFramesV1 = BoundedVec<MailboxFetchFrameV1, MAX_MAILBOX_FETCH_ITEMS>;

#[derive(Clone, PartialEq, Eq)]
pub enum MailboxProtocolResponseV1 {
    Resolve {
        request_id: MailboxRequestId,
        response: MailboxResolveResponseV1,
        card: Option<Box<HubCardV1>>,
    },
    Outcome {
        operation: MailboxOperationV1,
        request_id: MailboxRequestId,
        response: MailboxOutcomeResponseV1,
    },
    Fetch {
        request_id: MailboxRequestId,
        items: MailboxFetchFramesV1,
        complete: MailboxFetchCompleteV1,
    },
}

impl fmt::Debug for MailboxProtocolResponseV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (operation, outcome, item_count) = match self {
            Self::Resolve { response, .. } => (MailboxOperationV1::RESOLVE, response.outcome, None),
            Self::Outcome {
                operation,
                response,
                ..
            } => (*operation, response.outcome, None),
            Self::Fetch { complete, .. } => (
                MailboxOperationV1::FETCH,
                complete.outcome,
                Some(complete.item_count),
            ),
        };
        let mut debug = formatter.debug_struct("MailboxProtocolResponseV1");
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
pub struct MailboxPeerV1 {
    transport: AuthenticatedTransportPeer,
    direct_ip: Option<IpAddr>,
}

impl fmt::Debug for MailboxPeerV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MailboxPeerV1")
            .finish_non_exhaustive()
    }
}

impl MailboxPeerV1 {
    fn from_connection(connection: &HubConnection) -> Self {
        Self {
            transport: AuthenticatedTransportPeer::from_connection(connection),
            direct_ip: connection.direct_remote_ip(),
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
}

pub trait MailboxProtocolServiceV1: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: MailboxPeerV1,
        request: MailboxProtocolRequestV1,
    ) -> impl Future<Output = Result<MailboxProtocolResponseV1, MailboxProtocolServiceError>> + Send;
}

#[derive(Debug)]
pub struct MailboxProtocolHandlerV1<S> {
    service: S,
    limits: ProtocolLimits,
}

impl<S> MailboxProtocolHandlerV1<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(HubProtocol::Mailbox),
        }
    }
}

impl<S: MailboxProtocolServiceV1> HubProtocolHandler for MailboxProtocolHandlerV1<S> {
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
        let peer = MailboxPeerV1::from_connection(&connection);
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
) -> Result<MailboxProtocolRequestV1, AcceptError> {
    let carrier: MailboxCommandV1 = read_v1_frame(stream.recv_mut(), limits.frame_read_timeout)
        .await
        .map_err(AcceptError::from_err)?;
    let record = carrier.decode_record().map_err(AcceptError::from_err)?;
    let request_id = record.request_id;
    let operation = record.operation;
    match record.decode_payload().map_err(AcceptError::from_err)? {
        DecodedMailboxRecordV1::ResolveRequest(request) => Ok(MailboxProtocolRequestV1::Resolve {
            request_id,
            request,
        }),
        DecodedMailboxRecordV1::SubmitRequest(request) => {
            let item = match request.item_kind {
                MailboxItemKindV1::PACKET => MailboxItemFrameV1::Packet(
                    read_v1_frame(stream.recv_mut(), limits.frame_read_timeout)
                        .await
                        .map_err(AcceptError::from_err)?,
                ),
                MailboxItemKindV1::RECEIPT => MailboxItemFrameV1::Receipt(
                    read_v1_frame(stream.recv_mut(), limits.frame_read_timeout)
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
            Ok(MailboxProtocolRequestV1::Submit {
                request_id,
                request,
                item: Box::new(item),
            })
        }
        DecodedMailboxRecordV1::AuthorizedRequest(request)
            if operation == MailboxOperationV1::RESOLVER_UPDATE =>
        {
            let card = read_v1_frame(stream.recv_mut(), limits.frame_read_timeout)
                .await
                .map_err(AcceptError::from_err)?;
            let DecodedMailboxIntentV1::ResolverUpdate(intent) =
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
            Ok(MailboxProtocolRequestV1::ResolverUpdate {
                request_id,
                request,
                card: Box::new(card),
            })
        }
        DecodedMailboxRecordV1::AuthorizedRequest(request) => {
            Ok(MailboxProtocolRequestV1::Authorized {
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
    response: &MailboxProtocolResponseV1,
    limits: ProtocolLimits,
) -> Result<(), AcceptError> {
    match response {
        MailboxProtocolResponseV1::Resolve {
            request_id,
            response,
            card,
        } => {
            write_record(
                stream,
                &MailboxRecordV1::from_selected(
                    MailboxRecordRoleV1::RESPONSE,
                    MailboxOperationV1::RESOLVE,
                    *request_id,
                    response,
                )
                .map_err(AcceptError::from_err)?,
                limits,
            )
            .await?;
            if let Some(card) = card {
                write_v1_frame(stream.send_mut(), card.as_ref(), limits.frame_write_timeout)
                    .await
                    .map_err(AcceptError::from_err)?;
            }
        }
        MailboxProtocolResponseV1::Outcome {
            operation,
            request_id,
            response,
        } => {
            write_record(
                stream,
                &MailboxRecordV1::from_selected(
                    MailboxRecordRoleV1::RESPONSE,
                    *operation,
                    *request_id,
                    response,
                )
                .map_err(AcceptError::from_err)?,
                limits,
            )
            .await?;
        }
        MailboxProtocolResponseV1::Fetch {
            request_id,
            items,
            complete,
        } => {
            for item in items.as_slice() {
                write_record(
                    stream,
                    &MailboxRecordV1::from_selected(
                        MailboxRecordRoleV1::ITEM,
                        MailboxOperationV1::FETCH,
                        *request_id,
                        &item.header,
                    )
                    .map_err(AcceptError::from_err)?,
                    limits,
                )
                .await?;
                match &item.item {
                    MailboxItemFrameV1::Packet(packet) => {
                        write_v1_frame(stream.send_mut(), packet, limits.frame_write_timeout)
                            .await
                            .map_err(AcceptError::from_err)?;
                    }
                    MailboxItemFrameV1::Receipt(receipt) => {
                        write_v1_frame(stream.send_mut(), receipt, limits.frame_write_timeout)
                            .await
                            .map_err(AcceptError::from_err)?;
                    }
                }
            }
            write_record(
                stream,
                &MailboxRecordV1::from_selected(
                    MailboxRecordRoleV1::COMPLETE,
                    MailboxOperationV1::FETCH,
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
    record: &MailboxRecordV1,
    limits: ProtocolLimits,
) -> Result<(), AcceptError> {
    let carrier = MailboxCommandV1::from_record(record).map_err(AcceptError::from_err)?;
    write_v1_frame(stream.send_mut(), &carrier, limits.frame_write_timeout)
        .await
        .map_err(AcceptError::from_err)
}

#[derive(Clone, Copy)]
enum ResponseExpectation {
    Resolve(MailboxRequestId, FriendSubmissionSecretV1),
    Fetch(MailboxRequestId, u16),
    Outcome(MailboxOperationV1, MailboxRequestId),
}

impl ResponseExpectation {
    fn from_request(
        request: &MailboxProtocolRequestV1,
    ) -> Result<Self, MailboxProtocolServiceError> {
        Ok(match request {
            MailboxProtocolRequestV1::Resolve {
                request_id,
                request,
            } => Self::Resolve(*request_id, request.friend_submission_secret),
            MailboxProtocolRequestV1::Authorized {
                request_id,
                operation: MailboxOperationV1::FETCH,
                request,
            } => {
                let DecodedMailboxIntentV1::Fetch(intent) = request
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
    response: &MailboxProtocolResponseV1,
) -> Result<(), MailboxProtocolServiceError> {
    if expectation.request_id()
        != match response {
            MailboxProtocolResponseV1::Resolve { request_id, .. }
            | MailboxProtocolResponseV1::Outcome { request_id, .. }
            | MailboxProtocolResponseV1::Fetch { request_id, .. } => *request_id,
        }
    {
        return Err(MailboxProtocolServiceError::InvalidResponse);
    }
    match (expectation, response) {
        (
            ResponseExpectation::Resolve(_, expected_secret),
            MailboxProtocolResponseV1::Resolve { response, card, .. },
        ) => {
            response
                .validate_shape()
                .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
            if (response.outcome == MailboxOutcomeV1::FOUND) != card.is_some() {
                return Err(MailboxProtocolServiceError::InvalidResponse);
            }
            if let Some(card) = card {
                let proof = response
                    .manifest_proof
                    .as_ref()
                    .ok_or(MailboxProtocolServiceError::InvalidResponse)
                    .and_then(|proof| {
                        decode_canonical_body::<ManifestGovernanceProofV1>(proof.as_slice())
                            .map_err(|_| MailboxProtocolServiceError::InvalidResponse)
                    })?;
                if card.unsigned.friend_submission_secret != expected_secret
                    || card.unsigned.account_id != proof.manifest.id_body.account_id
                    || card.unsigned.manifest_id != proof.manifest.manifest_id
                    || card.unsigned.manifest_generation != proof.manifest.id_body.generation
                    || card.unsigned.mailbox_inbox_id != proof.manifest.id_body.mailbox_inbox_id
                {
                    return Err(MailboxProtocolServiceError::InvalidResponse);
                }
            }
        }
        (
            ResponseExpectation::Fetch(_, max_items),
            MailboxProtocolResponseV1::Fetch {
                items, complete, ..
            },
        ) => validate_fetch(items.as_slice(), complete, max_items)?,
        (
            ResponseExpectation::Outcome(expected_operation, _),
            MailboxProtocolResponseV1::Outcome {
                operation,
                response,
                ..
            },
        ) if expected_operation == *operation
            && !matches!(
                *operation,
                MailboxOperationV1::RESOLVE | MailboxOperationV1::FETCH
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
    items: &[MailboxFetchFrameV1],
    complete: &MailboxFetchCompleteV1,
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
