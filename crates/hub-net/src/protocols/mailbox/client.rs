use std::fmt;

use hub_core::{
    bounded::BoundedVec,
    codec::WireBody,
    control::MailboxCommand,
    hub_card::HubCard,
    ids::MailboxRequestId,
    mailbox::{
        DecodedMailboxRecord, MAX_MAILBOX_FETCH_ITEMS, MailboxAuthorizedRequest,
        MailboxFetchComplete, MailboxOutcomeResponse, MailboxRecord, MailboxResolveRequest,
        MailboxResolveResponse, MailboxSubmitRequest,
    },
    manifest_authority::ManifestAuthorityPage,
    wire::{MailboxItemKind, MailboxOperation, MailboxRecordRole},
};

use super::{
    FINISH_TIMEOUT, MailboxFetchFrame, MailboxFetchFrames, MailboxItemFrame,
    MailboxProtocolRequest, MailboxProtocolResponse, ResponseExpectation,
    reserve_fetch_complete_response_bytes, reserve_fetch_response_bytes, validate_response,
    write_authority_pages,
};
use crate::{
    FrameIoError, HubConnectError, HubConnectionEvents, HubDialer, HubProtocol, HubStreamError,
    IrohEndpoint, IrohEndpointAddr, MailboxFetchResponseFrameBudget, ProtocolLimits,
    read_frame_with_byte_budget, read_wire_body, write_wire_body,
};

#[derive(Clone, Debug)]
pub struct MailboxClient {
    dialer: HubDialer,
    fetch_response_byte_limit: usize,
}

impl MailboxClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::Mailbox),
            fetch_response_byte_limit: super::MAX_MAILBOX_FETCH_RESPONSE_BYTES,
        }
    }

    #[must_use]
    pub fn with_connection_events(connection_events: HubConnectionEvents) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::Mailbox).with_connection_events(connection_events),
            fetch_response_byte_limit: super::MAX_MAILBOX_FETCH_RESPONSE_BYTES,
        }
    }

    /// Applies a stricter local cap to one fetch response. It can never exceed
    /// the protocol maximum.
    #[must_use]
    pub fn with_fetch_response_byte_limit(mut self, limit: usize) -> Self {
        self.fetch_response_byte_limit = limit.min(super::MAX_MAILBOX_FETCH_RESPONSE_BYTES);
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
                    request: request.clone(),
                },
            )
            .await?;
        let MailboxProtocolResponse::Resolve { response, card, .. } = response else {
            return Err(MailboxClientError::InvalidResponse);
        };
        Ok(UnverifiedMailboxResolveResult { response, card })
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
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.submit_with_authority_pages(endpoint, destination, request_id, request, item, &[])
            .await
    }

    pub async fn submit_with_authority_pages(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request_id: MailboxRequestId,
        request: &MailboxSubmitRequest,
        item: &MailboxItemFrame,
        authority_pages: &[ManifestAuthorityPage],
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        let response = self
            .execute(
                endpoint,
                destination,
                MailboxProtocolRequest::Submit {
                    request_id,
                    request: Box::new(request.clone()),
                    item: Box::new(item.clone()),
                    authority_pages: authority_pages.to_vec(),
                },
            )
            .await?;
        outcome_from_response(response, MailboxOperation::SUBMIT)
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
        let MailboxProtocolResponse::Fetch {
            items, complete, ..
        } = response
        else {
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

    pub async fn refresh(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.control(endpoint, destination, MailboxOperation::REFRESH, request)
            .await
    }

    pub async fn delete(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequest,
    ) -> Result<MailboxOutcomeResponse, MailboxClientError> {
        self.control(endpoint, destination, MailboxOperation::DELETE, request)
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
        outcome_from_response(response, operation)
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
        outcome_from_response(response, operation)
    }

    async fn execute(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: MailboxProtocolRequest,
    ) -> Result<MailboxProtocolResponse, MailboxClientError> {
        validate_client_request(&request)?;
        let limits = self.dialer.limits();
        let (connection, stream) = tokio::time::timeout(limits.post_alpn_accept_timeout, async {
            let connection = self.dialer.connect(endpoint, destination).await?;
            let stream = connection.open_bi().await?;
            Ok::<_, MailboxClientError>((connection, stream))
        })
        .await
        .map_err(|_| MailboxClientError::Timeout)??;
        let result = match tokio::time::timeout(
            limits.connection_timeout,
            exchange(stream, &request, limits, self.fetch_response_byte_limit),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(MailboxClientError::Timeout),
        };
        connection.close(0u8.into(), b"mailbox complete");
        result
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
}

#[derive(Clone, PartialEq, Eq)]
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
) -> Result<MailboxProtocolResponse, MailboxClientError> {
    write_request(&mut stream, request, limits).await?;
    stream.finish_request()?;
    let expectation = ResponseExpectation::from_request(request)
        .map_err(|_| MailboxClientError::InvalidRequest)?;
    let response =
        read_response(&mut stream, expectation, limits, fetch_response_byte_limit).await?;
    validate_response(expectation, &response).map_err(|_| MailboxClientError::InvalidResponse)?;
    stream
        .require_response_end(FINISH_TIMEOUT)
        .await
        .map_err(|_| MailboxClientError::InvalidResponse)?;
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
        MailboxProtocolRequest::Submit { request, .. } => MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            operation,
            request_id,
            request.as_ref(),
        )?,
    };
    write_record(stream, &record, limits).await?;
    match request {
        MailboxProtocolRequest::ResolverUpdate { card, pages, .. } => {
            write_wire_body(stream.send_mut(), card.as_ref(), limits.frame_write_timeout).await?;
            for page in pages {
                write_wire_body(stream.send_mut(), page, limits.frame_write_timeout).await?;
            }
        }
        MailboxProtocolRequest::Submit {
            request,
            item,
            authority_pages,
            ..
        } => {
            match item.as_ref() {
                MailboxItemFrame::Packet(packet) => {
                    write_wire_body(stream.send_mut(), packet, limits.frame_write_timeout).await?;
                }
                MailboxItemFrame::Receipt(receipt) => {
                    write_wire_body(stream.send_mut(), receipt, limits.frame_write_timeout).await?;
                }
            }
            write_authority_pages(stream, &request.sender_manifest_proof, authority_pages).await?;
        }
        _ => {}
    }
    Ok(())
}

async fn read_response(
    stream: &mut crate::HubBiStream,
    expectation: ResponseExpectation,
    limits: ProtocolLimits,
    fetch_response_byte_limit: usize,
) -> Result<MailboxProtocolResponse, MailboxClientError> {
    match expectation {
        ResponseExpectation::Resolve(request_id, _) => {
            let record = read_record(stream, limits).await?;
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
                Some(Box::new(
                    read_wire_body(stream.recv_mut(), limits.frame_read_timeout)
                        .await
                        .map_err(map_response_frame_error)?,
                ))
            } else {
                None
            };
            Ok(MailboxProtocolResponse::Resolve {
                request_id,
                response,
                card,
            })
        }
        ResponseExpectation::Outcome(operation, request_id) => {
            let record = read_record(stream, limits).await?;
            if record.request_id != request_id || record.operation != operation {
                return Err(MailboxClientError::InvalidResponse);
            }
            let DecodedMailboxRecord::OutcomeResponse(response) = record
                .decode_payload()
                .map_err(|_| MailboxClientError::InvalidResponse)?
            else {
                return Err(MailboxClientError::InvalidResponse);
            };
            Ok(MailboxProtocolResponse::Outcome {
                operation,
                request_id,
                response,
            })
        }
        ResponseExpectation::Fetch(request_id, max_items) => {
            read_fetch_response(
                stream,
                request_id,
                max_items,
                limits,
                fetch_response_byte_limit,
            )
            .await
        }
    }
}

async fn read_fetch_response(
    stream: &mut crate::HubBiStream,
    request_id: MailboxRequestId,
    max_items: u16,
    limits: ProtocolLimits,
    fetch_response_byte_limit: usize,
) -> Result<MailboxProtocolResponse, MailboxClientError> {
    let mut items = Vec::new();
    let mut response_bytes = 0_usize;
    let mut frame_budget = MailboxFetchResponseFrameBudget::new(fetch_response_byte_limit);
    loop {
        let record = read_fetch_record(stream, limits, &mut frame_budget).await?;
        if record.request_id != request_id || record.operation != MailboxOperation::FETCH {
            return Err(MailboxClientError::InvalidResponse);
        }
        match record
            .decode_payload()
            .map_err(|_| MailboxClientError::InvalidResponse)?
        {
            DecodedMailboxRecord::FetchItem(header) => {
                if items.len() >= usize::from(max_items) || items.len() >= MAX_MAILBOX_FETCH_ITEMS {
                    return Err(MailboxClientError::InvalidResponse);
                }
                let item = match header.item_kind {
                    MailboxItemKind::PACKET => MailboxItemFrame::Packet(
                        read_fetch_wire_body(stream, limits.frame_read_timeout, &mut frame_budget)
                            .await?,
                    ),
                    MailboxItemKind::RECEIPT => MailboxItemFrame::Receipt(
                        read_fetch_wire_body(stream, limits.frame_read_timeout, &mut frame_budget)
                            .await?,
                    ),
                    _ => return Err(MailboxClientError::InvalidResponse),
                };
                let authority_pages =
                    read_fetch_authority_pages(stream, &header.manifest_proof, &mut frame_budget)
                        .await?;
                let frame = MailboxFetchFrame {
                    header,
                    item,
                    authority_pages,
                };
                response_bytes = reserve_fetch_response_bytes(response_bytes, request_id, &frame)
                    .map_err(|_| MailboxClientError::InvalidResponse)?;
                items.push(frame);
            }
            DecodedMailboxRecord::FetchComplete(complete) => {
                let canonical_response_bytes =
                    reserve_fetch_complete_response_bytes(response_bytes, request_id, &complete)
                        .map_err(|_| MailboxClientError::InvalidResponse)?;
                if canonical_response_bytes != frame_budget.used_bytes() {
                    return Err(MailboxClientError::InvalidResponse);
                }
                let items =
                    BoundedVec::new(items).map_err(|_| MailboxClientError::InvalidResponse)?;
                return Ok(MailboxProtocolResponse::Fetch {
                    request_id,
                    items,
                    complete,
                });
            }
            _ => return Err(MailboxClientError::InvalidResponse),
        }
    }
}

async fn read_fetch_record(
    stream: &mut crate::HubBiStream,
    limits: ProtocolLimits,
    budget: &mut MailboxFetchResponseFrameBudget,
) -> Result<MailboxRecord, MailboxClientError> {
    let carrier: MailboxCommand =
        read_fetch_wire_body(stream, limits.frame_read_timeout, budget).await?;
    carrier
        .decode_record()
        .map_err(|_| MailboxClientError::InvalidResponse)
}

async fn read_fetch_wire_body<T: WireBody>(
    stream: &mut crate::HubBiStream,
    deadline: std::time::Duration,
    budget: &mut MailboxFetchResponseFrameBudget,
) -> Result<T, MailboxClientError> {
    read_frame_with_byte_budget(stream.recv_mut(), &[T::MESSAGE_TYPE], deadline, budget)
        .await
        .map_err(map_response_frame_error)?
        .decode()
        .map_err(map_response_frame_error)
}

async fn read_fetch_authority_pages(
    stream: &mut crate::HubBiStream,
    authority: &hub_core::manifest_authority::ManifestAuthorityCarrier,
    budget: &mut MailboxFetchResponseFrameBudget,
) -> Result<Vec<ManifestAuthorityPage>, MailboxClientError> {
    if !authority.requires_pages() {
        return Ok(Vec::new());
    }
    let mut reader = super::super::friend_request::ManifestAuthorityPageReader::new(authority)
        .map_err(map_response_frame_error)?;
    let mut pages = Vec::new();
    loop {
        let page: ManifestAuthorityPage = read_fetch_wire_body(
            stream,
            crate::resources::AUTHORITY_PAGE_FRAME_TIMEOUT,
            budget,
        )
        .await?;
        let complete = reader.accept(&page).map_err(map_response_frame_error)?;
        pages.push(page);
        if complete {
            hub_core::manifest_authority::assemble_manifest_authority_pages(authority, &pages)
                .map_err(|_| MailboxClientError::InvalidResponse)?;
            return Ok(pages);
        }
    }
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

async fn read_record(
    stream: &mut crate::HubBiStream,
    limits: ProtocolLimits,
) -> Result<MailboxRecord, MailboxClientError> {
    let carrier: MailboxCommand = read_wire_body(stream.recv_mut(), limits.frame_read_timeout)
        .await
        .map_err(map_response_frame_error)?;
    carrier
        .decode_record()
        .map_err(|_| MailboxClientError::InvalidResponse)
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
        MailboxProtocolRequest::Submit {
            request,
            item,
            authority_pages,
            ..
        } => {
            if request.item_kind != item.kind()
                || item
                    .item_id()
                    .map_err(|_| MailboxClientError::InvalidRequest)?
                    != request.item_id
                || hub_core::manifest_authority::assemble_manifest_authority_pages(
                    &request.sender_manifest_proof,
                    authority_pages,
                )
                .is_err()
            {
                return Err(MailboxClientError::InvalidRequest);
            }
        }
        _ => {}
    }
    let _ = expectation;
    Ok(())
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
