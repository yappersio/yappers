use std::{collections::BTreeSet, fmt, future::Future, net::IpAddr, time::Duration};

use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    control::MailboxCommand,
    frame::FRAME_HEADER_LEN,
    hub_card::HubCard,
    ids::{MailboxItemId, MailboxRequestId},
    mailbox::{
        DecodedMailboxIntent, DecodedMailboxRecord, MAX_MAILBOX_FETCH_ITEMS,
        MailboxAuthorizedRequest, MailboxFetchComplete, MailboxFetchItem, MailboxOutcomeResponse,
        MailboxRecord, MailboxResolveRequest, MailboxResolveResponse, MailboxResolverAuthority,
        MailboxResolverGovernancePage, MailboxSubmitRequest, derive_mailbox_payload_hash,
        derive_mailbox_receipt_item_id, mailbox_packet_item_id,
    },
    manifest::ManifestGovernanceProof,
    manifest_authority::{ManifestAuthorityPage, assemble_manifest_authority_pages},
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

use super::friend_request::{read_authority_pages, write_authority_pages};

mod client;

pub use client::{
    MailboxClient, MailboxClientError, UnverifiedMailboxFetchResult, UnverifiedMailboxResolveResult,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
pub const MAX_MAILBOX_RESOLVER_GOVERNANCE_SESSION_BYTES: usize = 128 * 1024 * 1024;
/// Covers one maximum 64 MiB authority closure, its item frame, and fetch framing.
pub const MAX_MAILBOX_FETCH_RESPONSE_BYTES: usize = 128 * 1024 * 1024;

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
        pages: Vec<MailboxResolverGovernancePage>,
    },
    Submit {
        request_id: MailboxRequestId,
        request: Box<MailboxSubmitRequest>,
        item: Box<MailboxItemFrame>,
        authority_pages: Vec<ManifestAuthorityPage>,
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
    pub authority_pages: Vec<ManifestAuthorityPage>,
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
            let authority_pages =
                read_authority_pages(stream, &request.sender_manifest_proof, limits)
                    .await
                    .map_err(AcceptError::from_err)?;
            Ok(MailboxProtocolRequest::Submit {
                request_id,
                request: Box::new(request),
                item: Box::new(item),
                authority_pages,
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
            let pages =
                read_resolver_governance_pages(stream, limits, &request, &card, &intent.authority)
                    .await?;
            Ok(MailboxProtocolRequest::ResolverUpdate {
                request_id,
                request,
                card: Box::new(card),
                pages,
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

async fn read_resolver_governance_pages(
    stream: &mut crate::HubBiStream,
    limits: ProtocolLimits,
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
        let page: MailboxResolverGovernancePage =
            read_wire_body(stream.recv_mut(), limits.frame_read_timeout)
                .await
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
                write_authority_pages(
                    stream,
                    &item.header.manifest_proof,
                    &item.authority_pages,
                    limits,
                )
                .await
                .map_err(AcceptError::from_err)?;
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
    let mut response_bytes = 0_usize;
    for item in items {
        item.header
            .validate_shape()
            .map_err(|_| MailboxProtocolServiceError::InvalidResponse)?;
        if item.header.item_kind != item.item.kind()
            || item.header.item_id != item.item.item_id()?
            || assemble_manifest_authority_pages(&item.header.manifest_proof, &item.authority_pages)
                .is_err()
            || Some(item.header.lease_id) != complete.lease_id
            || Some(item.header.lease_expires_at_ms) != expected_expiry
            || !item_ids.insert(item.header.item_id)
        {
            return Err(MailboxProtocolServiceError::InvalidResponse);
        }
        response_bytes = reserve_fetch_response_bytes(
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

pub fn reserve_fetch_response_bytes(
    current: usize,
    request_id: MailboxRequestId,
    frame: &MailboxFetchFrame,
) -> Result<usize, MailboxProtocolServiceError> {
    let item = match &frame.item {
        MailboxItemFrame::Packet(packet) => MailboxFetchItemBody::Packet(packet),
        MailboxItemFrame::Receipt(receipt) => MailboxFetchItemBody::Receipt(receipt),
    };
    reserve_fetch_response_components(
        current,
        request_id,
        &frame.header,
        item,
        &frame.authority_pages,
    )
}

pub fn reserve_fetch_response_components(
    current: usize,
    request_id: MailboxRequestId,
    header: &MailboxFetchItem,
    item: MailboxFetchItemBody<'_>,
    authority_pages: &[ManifestAuthorityPage],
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
    let page_bytes = authority_pages.iter().try_fold(0_usize, |total, page| {
        total
            .checked_add(wire_body_bytes(page)?)
            .ok_or(MailboxProtocolServiceError::InvalidResponse)
    })?;
    current
        .checked_add(header_bytes)
        .and_then(|total| total.checked_add(item_bytes))
        .and_then(|total| total.checked_add(page_bytes))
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
    use std::sync::{Arc, Mutex};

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
            MailboxResolverAuthority, MailboxResolverGovernancePage,
            MailboxResolverGovernancePageEnvelopes, MailboxResolverUpdateIntent,
            derive_mailbox_payload_hash,
        },
        manifest::{DirectAddresses, RelayUrls, TransportBinding, TransportBindingUnsigned},
        wire::{
            Ed25519PublicKey, Ed25519Signature, FriendSubmissionSecret, GovernanceActionKind,
            MailboxOperation, WireVersion,
        },
    };

    use super::{
        ResolverGovernancePageReader, resolver_frame_bytes, validate_resolver_update_pages,
    };
    use crate::{
        EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder, IrohSecretKey, MailboxClient,
        MailboxPeer, MailboxProtocolHandler, MailboxProtocolRequest, MailboxProtocolResponse,
        MailboxProtocolService, MailboxProtocolServiceError,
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
        let transport_binding = TransportBinding {
            version: WireVersion::new(),
            unsigned: TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: ACCOUNT,
                device_id: DEVICE,
                device_generation: 1,
                iroh_endpoint_id: ENDPOINT,
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            },
            device_signature: Ed25519Signature::from_bytes([40; 64]),
        };
        HubCard {
            version: WireVersion::new(),
            unsigned: HubCardUnsigned {
                version: WireVersion::new(),
                account_id: ACCOUNT,
                rotation_epoch: 1,
                signer_device_id: DEVICE,
                signer_device_generation: 1,
                signer_public_key: Ed25519PublicKey::from_bytes([41; 32]),
                transport_binding,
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
}
