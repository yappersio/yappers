use std::{future::Future, time::Duration};

use hub_core::{
    device_catalog_v2::{
        CatalogPageV2, CatalogRequestV2, DeviceCatalogBodyV2, MAX_CATALOG_DESCRIPTORS,
    },
    ids::{CatalogIdV2, DocumentId},
    message::MessageTypeV2,
};
use iroh::protocol::AcceptError;

use crate::{
    AuthenticatedTransportPeer, FrameIoError, HubConnectError, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolLimits, read_frame_v2, write_v2_frame,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_CATALOG_PAGES: usize = MAX_CATALOG_DESCRIPTORS;

pub trait DeviceCatalogServiceV2: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: CatalogRequestV2,
    ) -> impl Future<Output = Result<Vec<CatalogPageV2>, DeviceCatalogServiceError>> + Send;
}

#[derive(Debug)]
pub struct DeviceCatalogHandlerV2<S> {
    service: S,
    limits: ProtocolLimits,
}

impl<S> DeviceCatalogHandlerV2<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(HubProtocol::DeviceCatalogV2),
        }
    }
}

impl<S: DeviceCatalogServiceV2> HubProtocolHandler for DeviceCatalogHandlerV2<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(AcceptError::from_err)?;
        let request = read_frame_v2(
            stream.recv_mut(),
            &[MessageTypeV2::DeviceCatalog],
            self.limits.frame_read_timeout,
        )
        .await
        .map_err(AcceptError::from_err)?
        .decode::<DeviceCatalogBodyV2>()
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
            let body = DeviceCatalogBodyV2::from_page(&page).map_err(AcceptError::from_err)?;
            write_v2_frame(stream.send_mut(), &body, self.limits.frame_write_timeout)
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
pub struct DeviceCatalogClientV2 {
    dialer: HubDialer,
}

impl DeviceCatalogClientV2 {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::DeviceCatalogV2),
        }
    }

    pub async fn fetch(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &CatalogRequestV2,
    ) -> Result<Vec<CatalogPageV2>, DeviceCatalogClientError> {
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

impl Default for DeviceCatalogClientV2 {
    fn default() -> Self {
        Self::new()
    }
}

async fn exchange_catalog(
    connection: &HubConnection,
    request: &CatalogRequestV2,
    limits: ProtocolLimits,
) -> Result<Vec<CatalogPageV2>, DeviceCatalogClientError> {
    let mut stream = connection.open_bi().await?;
    let request_body = DeviceCatalogBodyV2::from_request(request)?;
    write_v2_frame(stream.send_mut(), &request_body, limits.frame_write_timeout).await?;
    let mut pages = Vec::new();
    loop {
        if pages.len() == MAX_CATALOG_PAGES {
            return Err(DeviceCatalogClientError::InvalidPagination);
        }
        let page = read_frame_v2(
            stream.recv_mut(),
            &[MessageTypeV2::DeviceCatalog],
            limits.frame_read_timeout,
        )
        .await?
        .decode::<DeviceCatalogBodyV2>()?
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
    request: &CatalogRequestV2,
    pages: &[CatalogPageV2],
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
    request: &CatalogRequestV2,
    pages: &[CatalogPageV2],
) -> Result<(), DeviceCatalogClientError> {
    validate_page_sequence(request, pages).map_err(|_| DeviceCatalogClientError::InvalidPagination)
}

fn validate_page_sequence(request: &CatalogRequestV2, pages: &[CatalogPageV2]) -> Result<(), ()> {
    let mut catalog_id: Option<CatalogIdV2> = None;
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
    Body(#[from] hub_core::device_catalog_v2::DeviceCatalogV2Error),
    #[error("device catalog exchange deadline elapsed")]
    Timeout,
    #[error("device catalog response pagination is invalid")]
    InvalidPagination,
}
