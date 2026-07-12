use std::fmt;

use hub_core::{
    bounded::BoundedVec,
    control::MailboxCommandV1,
    hub_card::HubCardV1,
    ids::MailboxRequestId,
    mailbox::{
        DecodedMailboxRecordV1, MAX_MAILBOX_FETCH_ITEMS, MailboxAuthorizedRequestV1,
        MailboxFetchCompleteV1, MailboxOutcomeResponseV1, MailboxRecordV1, MailboxResolveRequestV1,
        MailboxResolveResponseV1, MailboxSubmitRequestV1,
    },
    wire::{MailboxItemKindV1, MailboxOperationV1, MailboxRecordRoleV1},
};

use super::{
    FINISH_TIMEOUT, MailboxFetchFrameV1, MailboxFetchFramesV1, MailboxItemFrameV1,
    MailboxProtocolRequestV1, MailboxProtocolResponseV1, ResponseExpectation, validate_response,
};
use crate::{
    FrameIoError, HubConnectError, HubConnection, HubConnectionEvents, HubDialer, HubProtocol,
    HubStreamError, IrohEndpoint, IrohEndpointAddr, ProtocolLimits, read_v1_frame, write_v1_frame,
};

#[derive(Clone, Debug)]
pub struct MailboxClientV1 {
    dialer: HubDialer,
}

impl MailboxClientV1 {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::Mailbox),
        }
    }

    #[must_use]
    pub fn with_connection_events(connection_events: HubConnectionEvents) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::Mailbox).with_connection_events(connection_events),
        }
    }

    pub async fn resolve(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request_id: MailboxRequestId,
        request: &MailboxResolveRequestV1,
    ) -> Result<UnverifiedMailboxResolveResultV1, MailboxClientError> {
        let response = self
            .execute(
                endpoint,
                destination,
                MailboxProtocolRequestV1::Resolve {
                    request_id,
                    request: request.clone(),
                },
            )
            .await?;
        let MailboxProtocolResponseV1::Resolve { response, card, .. } = response else {
            return Err(MailboxClientError::InvalidResponse);
        };
        Ok(UnverifiedMailboxResolveResultV1 { response, card })
    }

    pub async fn resolver_update(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequestV1,
        card: &HubCardV1,
    ) -> Result<MailboxOutcomeResponseV1, MailboxClientError> {
        self.authorized_with_card(endpoint, destination, request, card)
            .await
    }

    pub async fn submit(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request_id: MailboxRequestId,
        request: &MailboxSubmitRequestV1,
        item: &MailboxItemFrameV1,
    ) -> Result<MailboxOutcomeResponseV1, MailboxClientError> {
        let response = self
            .execute(
                endpoint,
                destination,
                MailboxProtocolRequestV1::Submit {
                    request_id,
                    request: request.clone(),
                    item: Box::new(item.clone()),
                },
            )
            .await?;
        outcome_from_response(response, MailboxOperationV1::SUBMIT)
    }

    pub async fn fetch(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequestV1,
    ) -> Result<UnverifiedMailboxFetchResultV1, MailboxClientError> {
        let response = self
            .execute(
                endpoint,
                destination,
                authorized_request(MailboxOperationV1::FETCH, request)?,
            )
            .await?;
        let MailboxProtocolResponseV1::Fetch {
            items, complete, ..
        } = response
        else {
            return Err(MailboxClientError::InvalidResponse);
        };
        Ok(UnverifiedMailboxFetchResultV1 { items, complete })
    }

    pub async fn lease_ack(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequestV1,
    ) -> Result<MailboxOutcomeResponseV1, MailboxClientError> {
        self.control(
            endpoint,
            destination,
            MailboxOperationV1::LEASE_ACK,
            request,
        )
        .await
    }

    pub async fn block(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequestV1,
    ) -> Result<MailboxOutcomeResponseV1, MailboxClientError> {
        self.control(endpoint, destination, MailboxOperationV1::BLOCK, request)
            .await
    }

    pub async fn refresh(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequestV1,
    ) -> Result<MailboxOutcomeResponseV1, MailboxClientError> {
        self.control(endpoint, destination, MailboxOperationV1::REFRESH, request)
            .await
    }

    pub async fn delete(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequestV1,
    ) -> Result<MailboxOutcomeResponseV1, MailboxClientError> {
        self.control(endpoint, destination, MailboxOperationV1::DELETE, request)
            .await
    }

    async fn authorized_with_card(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &MailboxAuthorizedRequestV1,
        card: &HubCardV1,
    ) -> Result<MailboxOutcomeResponseV1, MailboxClientError> {
        let operation = MailboxOperationV1::RESOLVER_UPDATE;
        let response = self
            .execute(
                endpoint,
                destination,
                MailboxProtocolRequestV1::ResolverUpdate {
                    request_id: request.command.unsigned.request_id,
                    request: Box::new(request.clone()),
                    card: Box::new(card.clone()),
                },
            )
            .await?;
        outcome_from_response(response, operation)
    }

    async fn control(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        operation: MailboxOperationV1,
        request: &MailboxAuthorizedRequestV1,
    ) -> Result<MailboxOutcomeResponseV1, MailboxClientError> {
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
        request: MailboxProtocolRequestV1,
    ) -> Result<MailboxProtocolResponseV1, MailboxClientError> {
        validate_client_request(&request)?;
        let connection = self.dialer.connect(endpoint, destination).await?;
        let result = match tokio::time::timeout(
            self.dialer.limits().connection_timeout,
            exchange(&connection, &request, self.dialer.limits()),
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

impl Default for MailboxClientV1 {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct UnverifiedMailboxResolveResultV1 {
    pub response: MailboxResolveResponseV1,
    pub card: Option<Box<HubCardV1>>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct UnverifiedMailboxFetchResultV1 {
    pub items: MailboxFetchFramesV1,
    pub complete: MailboxFetchCompleteV1,
}

impl fmt::Debug for UnverifiedMailboxResolveResultV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UnverifiedMailboxResolveResultV1")
            .field("outcome", &self.response.outcome)
            .field("card_present", &self.card.is_some())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for UnverifiedMailboxFetchResultV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UnverifiedMailboxFetchResultV1")
            .field("outcome", &self.complete.outcome)
            .field("item_count", &self.complete.item_count)
            .finish_non_exhaustive()
    }
}

async fn exchange(
    connection: &HubConnection,
    request: &MailboxProtocolRequestV1,
    limits: ProtocolLimits,
) -> Result<MailboxProtocolResponseV1, MailboxClientError> {
    let mut stream = connection.open_bi().await?;
    write_request(&mut stream, request, limits).await?;
    stream.finish_request()?;
    let expectation = ResponseExpectation::from_request(request)
        .map_err(|_| MailboxClientError::InvalidRequest)?;
    let response = read_response(&mut stream, expectation, limits).await?;
    validate_response(expectation, &response).map_err(|_| MailboxClientError::InvalidResponse)?;
    stream
        .require_response_end(FINISH_TIMEOUT)
        .await
        .map_err(|_| MailboxClientError::InvalidResponse)?;
    Ok(response)
}

async fn write_request(
    stream: &mut crate::HubBiStream,
    request: &MailboxProtocolRequestV1,
    limits: ProtocolLimits,
) -> Result<(), MailboxClientError> {
    let (operation, request_id) = (request.operation(), request.request_id());
    let record = match request {
        MailboxProtocolRequestV1::Resolve { request, .. } => MailboxRecordV1::from_selected(
            MailboxRecordRoleV1::REQUEST,
            operation,
            request_id,
            request,
        )?,
        MailboxProtocolRequestV1::ResolverUpdate { request, .. }
        | MailboxProtocolRequestV1::Authorized { request, .. } => MailboxRecordV1::from_selected(
            MailboxRecordRoleV1::REQUEST,
            operation,
            request_id,
            request.as_ref(),
        )?,
        MailboxProtocolRequestV1::Submit { request, .. } => MailboxRecordV1::from_selected(
            MailboxRecordRoleV1::REQUEST,
            operation,
            request_id,
            request,
        )?,
    };
    write_record(stream, &record, limits).await?;
    match request {
        MailboxProtocolRequestV1::ResolverUpdate { card, .. } => {
            write_v1_frame(stream.send_mut(), card.as_ref(), limits.frame_write_timeout).await?;
        }
        MailboxProtocolRequestV1::Submit { item, .. } => match item.as_ref() {
            MailboxItemFrameV1::Packet(packet) => {
                write_v1_frame(stream.send_mut(), packet, limits.frame_write_timeout).await?;
            }
            MailboxItemFrameV1::Receipt(receipt) => {
                write_v1_frame(stream.send_mut(), receipt, limits.frame_write_timeout).await?;
            }
        },
        _ => {}
    }
    Ok(())
}

async fn read_response(
    stream: &mut crate::HubBiStream,
    expectation: ResponseExpectation,
    limits: ProtocolLimits,
) -> Result<MailboxProtocolResponseV1, MailboxClientError> {
    match expectation {
        ResponseExpectation::Resolve(request_id, _) => {
            let record = read_record(stream, limits).await?;
            if record.request_id != request_id {
                return Err(MailboxClientError::InvalidResponse);
            }
            let DecodedMailboxRecordV1::ResolveResponse(response) = record
                .decode_payload()
                .map_err(|_| MailboxClientError::InvalidResponse)?
            else {
                return Err(MailboxClientError::InvalidResponse);
            };
            let card = if response.outcome == hub_core::wire::MailboxOutcomeV1::FOUND {
                Some(Box::new(
                    read_v1_frame(stream.recv_mut(), limits.frame_read_timeout)
                        .await
                        .map_err(map_response_frame_error)?,
                ))
            } else {
                None
            };
            Ok(MailboxProtocolResponseV1::Resolve {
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
            let DecodedMailboxRecordV1::OutcomeResponse(response) = record
                .decode_payload()
                .map_err(|_| MailboxClientError::InvalidResponse)?
            else {
                return Err(MailboxClientError::InvalidResponse);
            };
            Ok(MailboxProtocolResponseV1::Outcome {
                operation,
                request_id,
                response,
            })
        }
        ResponseExpectation::Fetch(request_id, max_items) => {
            read_fetch_response(stream, request_id, max_items, limits).await
        }
    }
}

async fn read_fetch_response(
    stream: &mut crate::HubBiStream,
    request_id: MailboxRequestId,
    max_items: u16,
    limits: ProtocolLimits,
) -> Result<MailboxProtocolResponseV1, MailboxClientError> {
    let mut items = Vec::new();
    loop {
        let record = read_record(stream, limits).await?;
        if record.request_id != request_id || record.operation != MailboxOperationV1::FETCH {
            return Err(MailboxClientError::InvalidResponse);
        }
        match record
            .decode_payload()
            .map_err(|_| MailboxClientError::InvalidResponse)?
        {
            DecodedMailboxRecordV1::FetchItem(header) => {
                if items.len() >= usize::from(max_items) || items.len() >= MAX_MAILBOX_FETCH_ITEMS {
                    return Err(MailboxClientError::InvalidResponse);
                }
                let item = match header.item_kind {
                    MailboxItemKindV1::PACKET => MailboxItemFrameV1::Packet(
                        read_v1_frame(stream.recv_mut(), limits.frame_read_timeout)
                            .await
                            .map_err(map_response_frame_error)?,
                    ),
                    MailboxItemKindV1::RECEIPT => MailboxItemFrameV1::Receipt(
                        read_v1_frame(stream.recv_mut(), limits.frame_read_timeout)
                            .await
                            .map_err(map_response_frame_error)?,
                    ),
                    _ => return Err(MailboxClientError::InvalidResponse),
                };
                items.push(MailboxFetchFrameV1 { header, item });
            }
            DecodedMailboxRecordV1::FetchComplete(complete) => {
                let items =
                    BoundedVec::new(items).map_err(|_| MailboxClientError::InvalidResponse)?;
                return Ok(MailboxProtocolResponseV1::Fetch {
                    request_id,
                    items,
                    complete,
                });
            }
            _ => return Err(MailboxClientError::InvalidResponse),
        }
    }
}

async fn write_record(
    stream: &mut crate::HubBiStream,
    record: &MailboxRecordV1,
    limits: ProtocolLimits,
) -> Result<(), MailboxClientError> {
    let carrier = MailboxCommandV1::from_record(record)?;
    write_v1_frame(stream.send_mut(), &carrier, limits.frame_write_timeout).await?;
    Ok(())
}

async fn read_record(
    stream: &mut crate::HubBiStream,
    limits: ProtocolLimits,
) -> Result<MailboxRecordV1, MailboxClientError> {
    let carrier: MailboxCommandV1 = read_v1_frame(stream.recv_mut(), limits.frame_read_timeout)
        .await
        .map_err(map_response_frame_error)?;
    carrier
        .decode_record()
        .map_err(|_| MailboxClientError::InvalidResponse)
}

fn map_response_frame_error(error: FrameIoError) -> MailboxClientError {
    match error {
        FrameIoError::UnexpectedMessageType { .. }
        | FrameIoError::UnexpectedMessageTypeV2 { .. }
        | FrameIoError::Frame(_)
        | FrameIoError::FrameV2(_)
        | FrameIoError::Canonical(_)
        | FrameIoError::CanonicalV2(_) => MailboxClientError::InvalidResponse,
        error => MailboxClientError::Frame(error),
    }
}

fn authorized_request(
    operation: MailboxOperationV1,
    request: &MailboxAuthorizedRequestV1,
) -> Result<MailboxProtocolRequestV1, MailboxClientError> {
    if request.command.unsigned.operation != operation {
        return Err(MailboxClientError::InvalidRequest);
    }
    Ok(MailboxProtocolRequestV1::Authorized {
        request_id: request.command.unsigned.request_id,
        operation,
        request: Box::new(request.clone()),
    })
}

fn validate_client_request(request: &MailboxProtocolRequestV1) -> Result<(), MailboxClientError> {
    let expectation = ResponseExpectation::from_request(request)
        .map_err(|_| MailboxClientError::InvalidRequest)?;
    match request {
        MailboxProtocolRequestV1::ResolverUpdate { request, card, .. } => {
            let hub_core::mailbox::DecodedMailboxIntentV1::ResolverUpdate(intent) =
                request.decode_intent()?
            else {
                return Err(MailboxClientError::InvalidRequest);
            };
            let card_bytes = hub_core::codec::encode_canonical_body(card.as_ref())?;
            if intent.hub_card_hash != hub_core::mailbox::derive_mailbox_payload_hash(&card_bytes) {
                return Err(MailboxClientError::InvalidRequest);
            }
        }
        MailboxProtocolRequestV1::Submit { request, item, .. } => {
            if request.item_kind != item.kind()
                || item
                    .item_id()
                    .map_err(|_| MailboxClientError::InvalidRequest)?
                    != request.item_id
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
    response: MailboxProtocolResponseV1,
    expected_operation: MailboxOperationV1,
) -> Result<MailboxOutcomeResponseV1, MailboxClientError> {
    let MailboxProtocolResponseV1::Outcome {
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
