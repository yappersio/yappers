use std::{future::Future, time::Duration};

use hub_core::{
    codec::{WireBody, encode_canonical_body},
    device_catalog::{
        CatalogHubCardRef, CatalogPage, CatalogRequest, DeviceCatalogBody, MAX_CATALOG_ENTRIES,
        MAX_CATALOG_ENTRY_BYTES, MAX_CATALOG_HUB_CARD_BYTES, MAX_CATALOG_HUB_CARDS,
        MAX_CATALOG_MANIFEST_BYTES, MAX_CATALOG_MANIFESTS, MAX_DEVICE_CATALOG_WIRE_BODY_BYTES,
        derive_catalog_hub_card_ref,
    },
    frame::FRAME_HEADER_LEN,
    ids::{CatalogId, DocumentId},
    manifest_authority::{ManifestAuthorityCarrier, ManifestAuthorityPage},
    message::MessageType,
};
use iroh::protocol::AcceptError;
use tokio::time::{Instant, timeout, timeout_at};

use crate::{
    AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT, AuthenticatedTransportPeer, AuthorityExchangeDeadline,
    AuthorityExchangeFrameBudget, AuthorityExchangePolicy, AuthorityTransferPermit,
    DEVICE_CATALOG_EXCHANGE_HARD_MAX, FrameIoError, HubConnectError, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolResourceError, read_frame_with_authority_exchange_admission,
    read_frame_with_authority_exchange_budget, write_frame_until,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_CATALOG_PAGES: usize =
    1 + MAX_CATALOG_ENTRIES + MAX_CATALOG_MANIFESTS + MAX_CATALOG_HUB_CARDS;
const MAX_CATALOG_PAGE_OVERHEAD_BYTES: usize = 16 * 1024;
pub const MAX_DEVICE_CATALOG_RESPONSE_BYTES: usize = MAX_CATALOG_ENTRIES * MAX_CATALOG_ENTRY_BYTES
    + MAX_CATALOG_MANIFEST_BYTES
    + MAX_CATALOG_HUB_CARD_BYTES
    + MAX_CATALOG_PAGES * (FRAME_HEADER_LEN + MAX_CATALOG_PAGE_OVERHEAD_BYTES);
const MAX_DEVICE_CATALOG_REQUEST_BYTES: u64 = FRAME_HEADER_LEN as u64
    + MAX_DEVICE_CATALOG_WIRE_BODY_BYTES as u64
    + AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT;
const MAX_DEVICE_CATALOG_EXCHANGE_BYTES: u64 =
    MAX_DEVICE_CATALOG_REQUEST_BYTES + MAX_DEVICE_CATALOG_RESPONSE_BYTES as u64;

pub trait DeviceCatalogService: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: CatalogRequest,
        manifest_authority: ManifestAuthorityCarrier,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> impl Future<Output = Result<Vec<CatalogPage>, DeviceCatalogServiceError>> + Send;
}

#[derive(Debug)]
pub struct DeviceCatalogHandler<S> {
    service: S,
    deadline_policy: AuthorityExchangePolicy,
    response_frame_limit: usize,
}

impl<S> DeviceCatalogHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            deadline_policy: production_deadline_policy(),
            response_frame_limit: MAX_DEVICE_CATALOG_RESPONSE_BYTES,
        }
    }

    #[must_use]
    pub fn with_deadline_policy(mut self, deadline_policy: AuthorityExchangePolicy) -> Self {
        self.deadline_policy = deadline_policy;
        self
    }

    pub fn with_response_frame_limit(
        mut self,
        response_frame_limit: usize,
    ) -> Result<Self, ProtocolResourceError> {
        validate_response_frame_limit(response_frame_limit)?;
        self.response_frame_limit = response_frame_limit;
        Ok(self)
    }
}

impl<S: DeviceCatalogService> HubProtocolHandler for DeviceCatalogHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)
            .map_err(AcceptError::from_err)?;
        let first_request_deadline = deadline
            .cumulative_deadline(0, MAX_DEVICE_CATALOG_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let mut stream = timeout_at(first_request_deadline, connection.accept_bi())
            .await
            .map_err(|_| {
                AcceptError::from_err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "device catalog stream accept deadline elapsed",
                ))
            })?
            .map_err(AcceptError::from_err)?;
        let request_body_deadline = deadline
            .cumulative_deadline(
                FRAME_HEADER_LEN as u64 + MAX_DEVICE_CATALOG_WIRE_BODY_BYTES as u64,
                MAX_DEVICE_CATALOG_EXCHANGE_BYTES,
            )
            .map_err(AcceptError::from_err)?;
        let mut request_budget = AuthorityExchangeFrameBudget::new(
            usize::try_from(MAX_DEVICE_CATALOG_REQUEST_BYTES).map_err(AcceptError::from_err)?,
        );
        let request_body = read_frame_with_authority_exchange_budget(
            stream.recv_mut(),
            &[MessageType::DeviceCatalog],
            first_request_deadline,
            request_body_deadline,
            deadline,
            &mut request_budget,
        )
        .await
        .map_err(AcceptError::from_err)?
        .decode::<DeviceCatalogBody>()
        .map_err(AcceptError::from_err)?;
        let manifest_authority = request_body
            .manifest_authority
            .clone()
            .ok_or_else(|| AcceptError::from_err(DeviceCatalogServiceError::Rejected))?;
        let request = request_body
            .decode_request()
            .map_err(AcceptError::from_err)?;
        if request.unsigned.initiator_endpoint_id != peer.endpoint_id() {
            return Err(AcceptError::from_err(
                DeviceCatalogServiceError::EndpointMismatch,
            ));
        }
        let mut authority_admission = connection.authority_transfer_resources().begin_transfer();
        let request_deadline = deadline
            .cumulative_deadline(
                MAX_DEVICE_CATALOG_REQUEST_BYTES,
                MAX_DEVICE_CATALOG_EXCHANGE_BYTES,
            )
            .map_err(AcceptError::from_err)?;
        let authority_pages = timeout_at(
            request_deadline,
            read_inbound_authority_pages(
                &mut stream,
                &manifest_authority,
                deadline,
                request_deadline,
                &mut request_budget,
                &mut authority_admission,
            ),
        )
        .await
        .map_err(|_| AcceptError::from_err(DeviceCatalogServiceError::Timeout))?
        .map_err(AcceptError::from_err)?;
        let request_wire_bytes =
            u64::try_from(request_budget.used_bytes()).map_err(AcceptError::from_err)?;
        let service_deadline = deadline
            .cumulative_deadline(request_wire_bytes, MAX_DEVICE_CATALOG_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        timeout_at(service_deadline, stream.require_request_end(FINISH_TIMEOUT))
            .await
            .map_err(|_| AcceptError::from_err(DeviceCatalogServiceError::Timeout))?
            .map_err(AcceptError::from_err)?;
        let pages = timeout_at(
            service_deadline,
            timeout(
                self.deadline_policy.service_allowance(),
                self.service
                    .handle(peer, request.clone(), manifest_authority, authority_pages),
            ),
        )
        .await
        .map_err(|_| AcceptError::from_err(DeviceCatalogServiceError::Timeout))?
        .map_err(|_| AcceptError::from_err(DeviceCatalogServiceError::Timeout))?
        .map_err(AcceptError::from_err)?;
        drop(authority_admission);
        let response = prepare_response(&request, &pages, self.response_frame_limit)
            .map_err(AcceptError::from_err)?;
        let response_wire_bytes =
            u64::try_from(response.wire_bytes).map_err(AcceptError::from_err)?;
        let total_wire_bytes = request_wire_bytes
            .checked_add(response_wire_bytes)
            .ok_or_else(|| {
                AcceptError::from_err(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)
            })?;
        let response_deadline = deadline
            .cumulative_deadline(total_wire_bytes, MAX_DEVICE_CATALOG_EXCHANGE_BYTES)
            .map_err(AcceptError::from_err)?;
        for body in response.bodies {
            write_body_until(&mut stream, &body, deadline, response_deadline)
                .await
                .map_err(AcceptError::from_err)?;
        }
        timeout_at(response_deadline, stream.finish_response(FINISH_TIMEOUT))
            .await
            .map_err(|_| AcceptError::from_err(DeviceCatalogServiceError::Timeout))?
            .map_err(AcceptError::from_err)
    }
}

#[derive(Clone, Debug)]
pub struct DeviceCatalogClient {
    dialer: HubDialer,
    deadline_policy: AuthorityExchangePolicy,
    response_frame_limit: usize,
}

impl DeviceCatalogClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::DeviceCatalog),
            deadline_policy: production_deadline_policy(),
            response_frame_limit: MAX_DEVICE_CATALOG_RESPONSE_BYTES,
        }
    }

    #[must_use]
    pub fn with_deadline_policy(deadline_policy: AuthorityExchangePolicy) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::DeviceCatalog),
            deadline_policy,
            response_frame_limit: MAX_DEVICE_CATALOG_RESPONSE_BYTES,
        }
    }

    pub fn with_response_frame_limit(
        mut self,
        response_frame_limit: usize,
    ) -> Result<Self, ProtocolResourceError> {
        validate_response_frame_limit(response_frame_limit)?;
        self.response_frame_limit = response_frame_limit;
        Ok(self)
    }

    pub async fn fetch(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &CatalogRequest,
        manifest_authority: &ManifestAuthorityCarrier,
        authority_pages: &[ManifestAuthorityPage],
    ) -> Result<Vec<CatalogPage>, DeviceCatalogClientError> {
        let prepared_request = prepare_request(request, manifest_authority, authority_pages)?;
        let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)?;
        let connect_deadline =
            deadline.cumulative_deadline(0, MAX_DEVICE_CATALOG_EXCHANGE_BYTES)?;
        let connection = timeout_at(connect_deadline, self.dialer.connect(endpoint, destination))
            .await
            .map_err(|_| DeviceCatalogClientError::Timeout)??;
        let result = exchange_catalog(
            &connection,
            request,
            prepared_request,
            deadline,
            self.response_frame_limit,
        )
        .await;
        connection.close(0u8.into(), b"device catalog complete");
        result
    }
}

impl Default for DeviceCatalogClient {
    fn default() -> Self {
        Self::new()
    }
}

async fn exchange_catalog(
    connection: &HubConnection,
    request: &CatalogRequest,
    prepared_request: PreparedFrames,
    deadline: AuthorityExchangeDeadline,
    response_frame_limit: usize,
) -> Result<Vec<CatalogPage>, DeviceCatalogClientError> {
    let request_wire_bytes = u64::try_from(prepared_request.wire_bytes)
        .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let request_deadline =
        deadline.cumulative_deadline(request_wire_bytes, MAX_DEVICE_CATALOG_EXCHANGE_BYTES)?;
    let mut stream = timeout_at(request_deadline, connection.open_bi())
        .await
        .map_err(|_| DeviceCatalogClientError::Timeout)??;
    for body in prepared_request.bodies {
        write_body_until(&mut stream, &body, deadline, request_deadline).await?;
    }
    stream.finish_request()?;
    let response_deadline = deadline.cumulative_deadline(
        request_wire_bytes
            .checked_add(response_frame_limit as u64)
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?,
        MAX_DEVICE_CATALOG_EXCHANGE_BYTES,
    )?;
    let mut response_budget = AuthorityExchangeFrameBudget::new(response_frame_limit);
    let mut pages = Vec::new();
    loop {
        if pages.len() == MAX_CATALOG_PAGES {
            return Err(DeviceCatalogClientError::InvalidPagination);
        }
        let header_deadline = if pages.is_empty() {
            request_deadline
        } else {
            deadline.frame_deadline(
                Instant::now(),
                FRAME_HEADER_LEN as u64,
                response_frame_limit as u64,
                response_deadline,
            )?
        };
        let page = read_frame_with_authority_exchange_budget(
            stream.recv_mut(),
            &[MessageType::DeviceCatalog],
            header_deadline,
            response_deadline,
            deadline,
            &mut response_budget,
        )
        .await?
        .decode::<DeviceCatalogBody>()?
        .decode_page()?;
        let complete = page.unsigned.complete;
        pages.push(page);
        validate_page_prefix(request, &pages)?;
        if complete {
            break;
        }
    }
    timeout_at(
        response_deadline,
        stream.require_response_end(FINISH_TIMEOUT),
    )
    .await
    .map_err(|_| DeviceCatalogClientError::Timeout)??;
    Ok(pages)
}

async fn read_inbound_authority_pages(
    stream: &mut crate::HubBiStream,
    authority: &ManifestAuthorityCarrier,
    deadline: AuthorityExchangeDeadline,
    phase_deadline: Instant,
    budget: &mut AuthorityExchangeFrameBudget,
    admission: &mut AuthorityTransferPermit,
) -> Result<Vec<ManifestAuthorityPage>, FrameIoError> {
    if !authority.requires_pages() {
        return Ok(Vec::new());
    }
    let mut reader = super::friend_request::ManifestAuthorityPageReader::new(authority)?;
    let mut pages = Vec::new();
    loop {
        let header_deadline = deadline.frame_deadline(
            Instant::now(),
            FRAME_HEADER_LEN as u64,
            MAX_DEVICE_CATALOG_REQUEST_BYTES,
            phase_deadline,
        )?;
        let body = read_frame_with_authority_exchange_admission(
            stream.recv_mut(),
            &[MessageType::DeviceCatalog],
            header_deadline,
            phase_deadline,
            deadline,
            budget,
            admission,
        )
        .await?
        .decode::<DeviceCatalogBody>()?;
        let page = body.decode_manifest_authority_page().map_err(|_| {
            FrameIoError::Canonical(hub_core::codec::CanonicalWireError::InvalidShape {
                body_name: "device-catalog-manifest-authority-page-v1",
                error: hub_core::codec::CanonicalShapeError::new("invalid manifest authority page"),
            })
        })?;
        let complete = reader.accept(&page)?;
        pages.push(page);
        if complete {
            hub_core::manifest_authority::assemble_manifest_authority_pages(authority, &pages)
                .map_err(|_| {
                    FrameIoError::Canonical(hub_core::codec::CanonicalWireError::InvalidShape {
                        body_name: "device-catalog-manifest-authority-page-v1",
                        error: hub_core::codec::CanonicalShapeError::new(
                            "invalid manifest authority page",
                        ),
                    })
                })?;
            return Ok(pages);
        }
    }
}

#[derive(Debug)]
struct PreparedFrames {
    bodies: Vec<Vec<u8>>,
    wire_bytes: usize,
}

fn prepare_request(
    request: &CatalogRequest,
    authority: &ManifestAuthorityCarrier,
    authority_pages: &[ManifestAuthorityPage],
) -> Result<PreparedFrames, DeviceCatalogClientError> {
    if authority.requires_pages() == authority_pages.is_empty() {
        return Err(DeviceCatalogClientError::InvalidAuthority);
    }
    let mut bodies = Vec::with_capacity(1 + authority_pages.len());
    bodies.push(encode_body(&DeviceCatalogBody::from_request(
        request,
        authority.clone(),
    )?)?);
    for page in authority_pages {
        bodies.push(encode_body(
            &DeviceCatalogBody::from_manifest_authority_page(page)?,
        )?);
    }
    let request_limit = usize::try_from(MAX_DEVICE_CATALOG_REQUEST_BYTES)
        .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let wire_bytes =
        admitted_wire_bytes(&bodies, request_limit).map_err(DeviceCatalogClientError::from)?;
    Ok(PreparedFrames { bodies, wire_bytes })
}

fn prepare_response(
    request: &CatalogRequest,
    pages: &[CatalogPage],
    response_frame_limit: usize,
) -> Result<PreparedFrames, DeviceCatalogServiceError> {
    validate_pages(request, pages)?;
    let bodies = pages
        .iter()
        .map(|page| {
            DeviceCatalogBody::from_page(page)
                .map_err(|_| DeviceCatalogServiceError::InvalidPagination)
                .and_then(|body| {
                    encode_canonical_body(&body)
                        .map_err(|_| DeviceCatalogServiceError::InvalidPagination)
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let wire_bytes = admitted_wire_bytes(&bodies, response_frame_limit)
        .map_err(|_| DeviceCatalogServiceError::ResponseTooLarge)?;
    Ok(PreparedFrames { bodies, wire_bytes })
}

fn production_deadline_policy() -> AuthorityExchangePolicy {
    AuthorityExchangePolicy::production(DEVICE_CATALOG_EXCHANGE_HARD_MAX)
        .expect("device catalog production deadline policy must be valid")
}

fn validate_response_frame_limit(limit: usize) -> Result<(), ProtocolResourceError> {
    if limit == 0 || limit > MAX_DEVICE_CATALOG_RESPONSE_BYTES {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit);
    }
    Ok(())
}

fn encode_body<T: WireBody>(value: &T) -> Result<Vec<u8>, FrameIoError> {
    encode_canonical_body(value).map_err(FrameIoError::Canonical)
}

fn admitted_wire_bytes(bodies: &[Vec<u8>], limit: usize) -> Result<usize, ProtocolResourceError> {
    bodies.iter().try_fold(0_usize, |current, body| {
        reserve_wire_bytes(current, body.len(), limit)
    })
}

fn reserve_wire_bytes(
    current: usize,
    body_len: usize,
    limit: usize,
) -> Result<usize, ProtocolResourceError> {
    let frame_bytes = FRAME_HEADER_LEN
        .checked_add(body_len)
        .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let total = current
        .checked_add(frame_bytes)
        .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    if total > limit {
        return Err(ProtocolResourceError::AuthorityExchangeByteLimit);
    }
    Ok(total)
}

async fn write_body_until(
    stream: &mut crate::HubBiStream,
    body: &[u8],
    deadline: AuthorityExchangeDeadline,
    phase_deadline: Instant,
) -> Result<(), FrameIoError> {
    let frame_bytes = u64::try_from(
        FRAME_HEADER_LEN
            .checked_add(body.len())
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?,
    )
    .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let frame_deadline = deadline.frame_deadline(
        Instant::now(),
        frame_bytes,
        MAX_DEVICE_CATALOG_EXCHANGE_BYTES,
        phase_deadline,
    )?;
    write_frame_until(
        stream.send_mut(),
        MessageType::DeviceCatalog,
        body,
        frame_deadline,
    )
    .await
}

fn validate_pages(
    request: &CatalogRequest,
    pages: &[CatalogPage],
) -> Result<(), DeviceCatalogServiceError> {
    if pages.is_empty() || pages.len() > MAX_CATALOG_PAGES {
        return Err(DeviceCatalogServiceError::InvalidPagination);
    }
    validate_page_sequence(request, pages)
        .map_err(|_| DeviceCatalogServiceError::InvalidPagination)?;
    if !pages.last().is_some_and(|page| page.unsigned.complete) {
        return Err(DeviceCatalogServiceError::InvalidPagination);
    }
    Ok(())
}

fn validate_page_prefix(
    request: &CatalogRequest,
    pages: &[CatalogPage],
) -> Result<(), DeviceCatalogClientError> {
    validate_page_sequence(request, pages).map_err(|_| DeviceCatalogClientError::InvalidPagination)
}

fn validate_page_sequence(request: &CatalogRequest, pages: &[CatalogPage]) -> Result<(), ()> {
    let mut catalog_id: Option<CatalogId> = None;
    let mut prior_cursor: Option<DocumentId> = None;
    let mut prior_manifest_cursor: Option<hub_core::device_catalog::CatalogManifestRef> = None;
    let mut prior_hub_card_cursor: Option<CatalogHubCardRef> = None;
    let mut total_entries = 0_usize;
    let mut total_manifests = 0_usize;
    let mut total_hub_cards = 0_usize;
    let mut total_manifest_bytes = 0_usize;
    let mut total_hub_card_bytes = 0_usize;
    let mut entries_started = false;
    let mut hub_cards_started = false;
    for (index, page) in pages.iter().enumerate() {
        let unsigned = &page.unsigned;
        if unsigned.request_id != request.request_id
            || unsigned.request_nonce != request.unsigned.request_nonce
            || unsigned.account_id != request.unsigned.account_id
            || unsigned.initiator_endpoint_id != request.unsigned.initiator_endpoint_id
            || unsigned.responder_endpoint_id != request.unsigned.responder_endpoint_id
            || unsigned.page_index != index as u32
            || catalog_id.is_some_and(|expected| expected != unsigned.catalog_id)
            || (index + 1 < pages.len() && unsigned.complete)
        {
            return Err(());
        }
        if unsigned.entries.len() > usize::from(request.unsigned.limit)
            || unsigned.manifests.len() > usize::from(request.unsigned.limit)
            || unsigned.hub_cards.len() > usize::from(request.unsigned.limit)
            || ((hub_cards_started || entries_started) && !unsigned.manifests.is_empty())
            || (entries_started && !unsigned.hub_cards.is_empty())
        {
            return Err(());
        }
        hub_cards_started |= !unsigned.hub_cards.is_empty();
        entries_started |= !unsigned.entries.is_empty();
        total_entries = total_entries
            .checked_add(unsigned.entries.len())
            .filter(|count| *count <= MAX_CATALOG_ENTRIES)
            .ok_or(())?;
        total_manifests = total_manifests
            .checked_add(unsigned.manifests.len())
            .filter(|count| *count <= MAX_CATALOG_MANIFESTS)
            .ok_or(())?;
        total_hub_cards = total_hub_cards
            .checked_add(unsigned.hub_cards.len())
            .filter(|count| *count <= MAX_CATALOG_HUB_CARDS)
            .ok_or(())?;
        for manifest in unsigned.manifests.as_slice() {
            total_manifest_bytes = total_manifest_bytes
                .checked_add(encode_canonical_body(manifest).map_err(|_| ())?.len())
                .filter(|bytes| *bytes <= MAX_CATALOG_MANIFEST_BYTES)
                .ok_or(())?;
        }
        for card in unsigned.hub_cards.as_slice() {
            total_hub_card_bytes = total_hub_card_bytes
                .checked_add(encode_canonical_body(card).map_err(|_| ())?.len())
                .filter(|bytes| *bytes <= MAX_CATALOG_HUB_CARD_BYTES)
                .ok_or(())?;
        }
        if let (Some(cursor), Some(first)) = (
            prior_cursor,
            unsigned
                .entries
                .as_slice()
                .first()
                .map(|entry| entry.document_id),
        ) && first <= cursor
        {
            return Err(());
        }
        if let (Some(cursor), Some(first)) = (
            prior_hub_card_cursor,
            unsigned
                .hub_cards
                .as_slice()
                .first()
                .map(derive_catalog_hub_card_ref)
                .transpose()
                .map_err(|_| ())?,
        ) && first <= cursor
        {
            return Err(());
        }
        if let (Some(cursor), Some(first)) = (
            prior_manifest_cursor,
            unsigned.manifests.as_slice().first().map(|manifest| {
                hub_core::device_catalog::CatalogManifestRef {
                    account_id: manifest.id_body.account_id,
                    manifest_id: manifest.manifest_id,
                }
            }),
        ) && first <= cursor
        {
            return Err(());
        }
        catalog_id = Some(unsigned.catalog_id);
        prior_cursor = unsigned.next_cursor;
        prior_manifest_cursor = unsigned.next_manifest_cursor;
        prior_hub_card_cursor = unsigned.next_hub_card_cursor;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceCatalogServiceError {
    #[error("device catalog application rejected the request")]
    Rejected,
    #[error("device catalog initiator EndpointId does not match the connection")]
    EndpointMismatch,
    #[error("device catalog service produced invalid pagination")]
    InvalidPagination,
    #[error("device catalog response exceeds the aggregate framed-byte budget")]
    ResponseTooLarge,
    #[error("device catalog exchange deadline elapsed")]
    Timeout,
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceCatalogClientError {
    #[error(transparent)]
    Connect(#[from] HubConnectError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error(transparent)]
    Resource(#[from] ProtocolResourceError),
    #[error(transparent)]
    Body(#[from] hub_core::device_catalog::DeviceCatalogError),
    #[error("device catalog manifest authority pages do not match carrier")]
    InvalidAuthority,
    #[error("device catalog exchange deadline elapsed")]
    Timeout,
    #[error("device catalog response pagination is invalid")]
    InvalidPagination,
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedVec,
        device_catalog::{CatalogEntry, CatalogPageUnsigned, CatalogRequestUnsigned},
        device_sync::SyncHeads,
        document::SyncDocumentDescriptor,
        governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
        ids::{AccountId, CatalogPageId, CatalogRequestId, DeviceId, IrohEndpointId, ManifestId},
        wire::{CatalogRequestNonce, DocumentKind, Ed25519Signature, WireVersion},
    };

    use super::*;

    #[test]
    fn catalog_response_cap_and_preflight_fail_closed() {
        let mut inbound = AuthorityExchangeFrameBudget::new(MAX_DEVICE_CATALOG_RESPONSE_BYTES);
        inbound
            .reserve_frame_bytes(MAX_DEVICE_CATALOG_RESPONSE_BYTES - 1)
            .unwrap();
        assert_eq!(
            inbound.reserve_frame_bytes(2).unwrap_err(),
            ProtocolResourceError::AuthorityExchangeByteLimit
        );
        assert_eq!(inbound.used_bytes(), MAX_DEVICE_CATALOG_RESPONSE_BYTES - 1);
        let payload_limit = MAX_CATALOG_ENTRIES * MAX_CATALOG_ENTRY_BYTES
            + MAX_CATALOG_MANIFEST_BYTES
            + MAX_CATALOG_HUB_CARD_BYTES;
        assert!(MAX_DEVICE_CATALOG_RESPONSE_BYTES > payload_limit);
        assert!(
            MAX_DEVICE_CATALOG_RESPONSE_BYTES
                <= usize::try_from(AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT).unwrap()
        );
        assert_eq!(
            reserve_wire_bytes(
                MAX_DEVICE_CATALOG_RESPONSE_BYTES - FRAME_HEADER_LEN,
                0,
                MAX_DEVICE_CATALOG_RESPONSE_BYTES,
            )
            .unwrap(),
            MAX_DEVICE_CATALOG_RESPONSE_BYTES
        );
        assert_eq!(
            reserve_wire_bytes(
                MAX_DEVICE_CATALOG_RESPONSE_BYTES - FRAME_HEADER_LEN,
                1,
                MAX_DEVICE_CATALOG_RESPONSE_BYTES,
            )
            .unwrap_err(),
            ProtocolResourceError::AuthorityExchangeByteLimit
        );
        assert_eq!(
            reserve_wire_bytes(usize::MAX, 0, usize::MAX).unwrap_err(),
            ProtocolResourceError::AuthorityExchangeArithmeticOverflow
        );
    }

    #[test]
    fn catalog_production_deadline_covers_exact_admitted_exchange() {
        let policy = production_deadline_policy();
        assert!(
            policy
                .admitted_exchange_duration(
                    MAX_DEVICE_CATALOG_EXCHANGE_BYTES,
                    MAX_DEVICE_CATALOG_EXCHANGE_BYTES,
                )
                .unwrap()
                <= DEVICE_CATALOG_EXCHANGE_HARD_MAX
        );
        assert_eq!(
            policy
                .admitted_exchange_duration(
                    MAX_DEVICE_CATALOG_EXCHANGE_BYTES + 1,
                    MAX_DEVICE_CATALOG_EXCHANGE_BYTES,
                )
                .unwrap_err(),
            ProtocolResourceError::AuthorityExchangeByteLimit
        );
        assert_eq!(
            policy
                .admitted_exchange_duration(u64::MAX, u64::MAX)
                .unwrap_err(),
            ProtocolResourceError::AuthorityExchangeArithmeticOverflow
        );
    }

    #[test]
    fn aggregate_catalog_entry_limit_fails_during_prefix_validation() {
        let account_id = AccountId::from_bytes([1; 32]);
        let scope_id = derive_scope_id(&ScopeIdBody::account(account_id)).unwrap();
        let mut entries = (0_u32..=MAX_CATALOG_ENTRIES as u32)
            .map(|partition| {
                let descriptor = SyncDocumentDescriptor::account(DocumentIdBody {
                    version: WireVersion::new(),
                    scope_id,
                    document_kind: DocumentKind::NOTE,
                    partition,
                    generation: 1,
                });
                CatalogEntry {
                    version: WireVersion::new(),
                    document_id: descriptor.derive_document_id().unwrap(),
                    descriptor,
                    heads: SyncHeads::new(Vec::new()).unwrap(),
                }
            })
            .collect::<Vec<_>>();
        entries.sort_by_key(|entry| entry.document_id);
        let request_id = CatalogRequestId::from_bytes([2; 32]);
        let request = CatalogRequest {
            version: WireVersion::new(),
            request_id,
            unsigned: CatalogRequestUnsigned {
                version: WireVersion::new(),
                account_id,
                requester_device_id: DeviceId::from_bytes([3; 32]),
                requester_device_generation: 1,
                requester_manifest_id: ManifestId::from_bytes([4; 32]),
                initiator_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
                responder_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
                request_nonce: CatalogRequestNonce::from_bytes([7; 32]),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                limit: 256,
            },
            device_signature: Ed25519Signature::from_bytes([8; 64]),
        };
        let catalog_id = CatalogId::from_bytes([9; 32]);
        let pages = entries
            .chunks(256)
            .enumerate()
            .map(|(index, chunk)| {
                let complete = index + 1 == entries.len().div_ceil(256);
                CatalogPage {
                    version: WireVersion::new(),
                    page_id: CatalogPageId::from_bytes([10; 32]),
                    unsigned: CatalogPageUnsigned {
                        version: WireVersion::new(),
                        request_id,
                        request_nonce: request.unsigned.request_nonce,
                        account_id,
                        responder_device_id: DeviceId::from_bytes([11; 32]),
                        responder_device_generation: 1,
                        responder_manifest_id: ManifestId::from_bytes([4; 32]),
                        initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
                        responder_endpoint_id: request.unsigned.responder_endpoint_id,
                        catalog_id,
                        page_index: index as u32,
                        entries: BoundedVec::new(chunk.to_vec()).unwrap(),
                        manifests: BoundedVec::new(Vec::new()).unwrap(),
                        hub_cards: BoundedVec::new(Vec::new()).unwrap(),
                        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                        next_cursor: (!complete).then(|| chunk.last().unwrap().document_id),
                        next_manifest_cursor: None,
                        next_hub_card_cursor: None,
                        complete,
                    },
                    responder_signature: Ed25519Signature::from_bytes([12; 64]),
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(validate_page_sequence(&request, &pages), Err(()));
    }
}
