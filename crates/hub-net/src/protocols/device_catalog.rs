use std::{future::Future, time::Duration};

use hub_core::{
    device_catalog::{CatalogPage, CatalogRequest, DeviceCatalogBody, MAX_CATALOG_DESCRIPTORS},
    ids::{CatalogId, DocumentId},
    message::MessageType,
};
use iroh::protocol::AcceptError;

use crate::{
    AuthenticatedTransportPeer, FrameIoError, HubConnectError, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolLimits, read_frame, write_wire_body,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_CATALOG_PAGES: usize = MAX_CATALOG_DESCRIPTORS;

pub trait DeviceCatalogService: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: CatalogRequest,
    ) -> impl Future<Output = Result<Vec<CatalogPage>, DeviceCatalogServiceError>> + Send;
}

#[derive(Debug)]
pub struct DeviceCatalogHandler<S> {
    service: S,
    limits: ProtocolLimits,
}

impl<S> DeviceCatalogHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(HubProtocol::DeviceCatalog),
        }
    }
}

impl<S: DeviceCatalogService> HubProtocolHandler for DeviceCatalogHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(AcceptError::from_err)?;
        let request = read_frame(
            stream.recv_mut(),
            &[MessageType::DeviceCatalog],
            self.limits.frame_read_timeout,
        )
        .await
        .map_err(AcceptError::from_err)?
        .decode::<DeviceCatalogBody>()
        .map_err(AcceptError::from_err)?
        .decode_request()
        .map_err(AcceptError::from_err)?;
        let pages = self
            .service
            .handle(peer, request.clone())
            .await
            .map_err(AcceptError::from_err)?;
        validate_pages(&request, &pages).map_err(AcceptError::from_err)?;
        for page in pages {
            let body = DeviceCatalogBody::from_page(&page).map_err(AcceptError::from_err)?;
            write_wire_body(stream.send_mut(), &body, self.limits.frame_write_timeout)
                .await
                .map_err(AcceptError::from_err)?;
        }
        stream
            .finish_session(FINISH_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)
    }
}

#[derive(Clone, Debug)]
pub struct DeviceCatalogClient {
    dialer: HubDialer,
}

impl DeviceCatalogClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::DeviceCatalog),
        }
    }

    pub async fn fetch(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &CatalogRequest,
    ) -> Result<Vec<CatalogPage>, DeviceCatalogClientError> {
        let connection = self.dialer.connect(endpoint, destination).await?;
        let result = match tokio::time::timeout(
            self.dialer.limits().connection_timeout,
            exchange_catalog(&connection, request, self.dialer.limits()),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(DeviceCatalogClientError::Timeout),
        };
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
    limits: ProtocolLimits,
) -> Result<Vec<CatalogPage>, DeviceCatalogClientError> {
    let mut stream = connection.open_bi().await?;
    let request_body = DeviceCatalogBody::from_request(request)?;
    write_wire_body(stream.send_mut(), &request_body, limits.frame_write_timeout).await?;
    let mut pages = Vec::new();
    loop {
        if pages.len() == MAX_CATALOG_PAGES {
            return Err(DeviceCatalogClientError::InvalidPagination);
        }
        let page = read_frame(
            stream.recv_mut(),
            &[MessageType::DeviceCatalog],
            limits.frame_read_timeout,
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
    stream.finish_session(FINISH_TIMEOUT).await?;
    Ok(pages)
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
        if unsigned.descriptors.len() > usize::from(request.unsigned.limit) {
            return Err(());
        }
        if let (Some(cursor), Some(first)) = (
            prior_cursor,
            unsigned
                .descriptors
                .as_slice()
                .first()
                .map(|descriptor| descriptor.derive_document_id()),
        ) && first.map_err(|_| ())? <= cursor
        {
            return Err(());
        }
        catalog_id = Some(unsigned.catalog_id);
        prior_cursor = unsigned.next_cursor;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceCatalogServiceError {
    #[error("device catalog application rejected the request")]
    Rejected,
    #[error("device catalog service produced invalid pagination")]
    InvalidPagination,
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
    Body(#[from] hub_core::device_catalog::DeviceCatalogError),
    #[error("device catalog exchange deadline elapsed")]
    Timeout,
    #[error("device catalog response pagination is invalid")]
    InvalidPagination,
}
