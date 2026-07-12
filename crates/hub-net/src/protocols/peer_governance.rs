use std::{future::Future, time::Duration};

use hub_core::{
    ids::{DeviceId, GovernanceOpId, ManifestId, PeerGovernanceClosureIdV2},
    message::MessageTypeV2,
    peer_governance::MAX_PEER_GOVERNANCE_RECORDS,
    peer_governance_v2::{PeerGovernanceBodyV2, PeerGovernancePageV2, PeerGovernanceRequestV2},
};
use iroh::protocol::AcceptError;

use crate::{
    AuthenticatedTransportPeer, FrameIoError, HubConnectError, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolLimits, read_frame_v2, write_v2_frame,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PEER_GOVERNANCE_PAGES: usize = MAX_PEER_GOVERNANCE_RECORDS;

pub trait PeerGovernanceServiceV2: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: PeerGovernanceRequestV2,
    ) -> impl Future<Output = Result<Vec<PeerGovernancePageV2>, PeerGovernanceServiceError>> + Send;
}

#[derive(Debug)]
pub struct PeerGovernanceHandlerV2<S> {
    service: S,
    limits: ProtocolLimits,
}

impl<S> PeerGovernanceHandlerV2<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(HubProtocol::PeerGovernanceV2),
        }
    }
}

impl<S: PeerGovernanceServiceV2> HubProtocolHandler for PeerGovernanceHandlerV2<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(AcceptError::from_err)?;
        let request = read_frame_v2(
            stream.recv_mut(),
            &[MessageTypeV2::PeerGovernance],
            self.limits.frame_read_timeout,
        )
        .await
        .map_err(AcceptError::from_err)?
        .decode::<PeerGovernanceBodyV2>()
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
            let body = PeerGovernanceBodyV2::from_page(&page).map_err(AcceptError::from_err)?;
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
pub struct PeerGovernanceClientV2 {
    dialer: HubDialer,
}

impl PeerGovernanceClientV2 {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::PeerGovernanceV2),
        }
    }

    pub async fn fetch(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &PeerGovernanceRequestV2,
    ) -> Result<Vec<PeerGovernancePageV2>, PeerGovernanceClientError> {
        let connection = self.dialer.connect(endpoint, destination).await?;
        let result = match tokio::time::timeout(
            self.dialer.limits().connection_timeout,
            exchange_governance(&connection, request, self.dialer.limits()),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(PeerGovernanceClientError::Timeout),
        };
        connection.close(0u8.into(), b"peer governance complete");
        result
    }
}

impl Default for PeerGovernanceClientV2 {
    fn default() -> Self {
        Self::new()
    }
}

async fn exchange_governance(
    connection: &HubConnection,
    request: &PeerGovernanceRequestV2,
    limits: ProtocolLimits,
) -> Result<Vec<PeerGovernancePageV2>, PeerGovernanceClientError> {
    let mut stream = connection.open_bi().await?;
    let request_body = PeerGovernanceBodyV2::from_request(request)?;
    write_v2_frame(stream.send_mut(), &request_body, limits.frame_write_timeout).await?;
    let mut pages = Vec::new();
    loop {
        if pages.len() == MAX_PEER_GOVERNANCE_PAGES {
            return Err(PeerGovernanceClientError::InvalidPagination);
        }
        let page = read_frame_v2(
            stream.recv_mut(),
            &[MessageTypeV2::PeerGovernance],
            limits.frame_read_timeout,
        )
        .await?
        .decode::<PeerGovernanceBodyV2>()?
        .decode_page()?;
        let complete = page.unsigned.complete;
        pages.push(page);
        validate_page_sequence(request, &pages)
            .map_err(|_| PeerGovernanceClientError::InvalidPagination)?;
        if complete {
            break;
        }
    }
    stream.finish_session(FINISH_TIMEOUT).await?;
    Ok(pages)
}

fn validate_pages(
    request: &PeerGovernanceRequestV2,
    pages: &[PeerGovernancePageV2],
) -> Result<(), PeerGovernanceServiceError> {
    if pages.is_empty() || pages.len() > MAX_PEER_GOVERNANCE_PAGES {
        return Err(PeerGovernanceServiceError::InvalidPagination);
    }
    validate_page_sequence(request, pages)
        .map_err(|_| PeerGovernanceServiceError::InvalidPagination)?;
    if !pages.last().is_some_and(|page| page.unsigned.complete) {
        return Err(PeerGovernanceServiceError::InvalidPagination);
    }
    Ok(())
}

fn validate_page_sequence(
    request: &PeerGovernanceRequestV2,
    pages: &[PeerGovernancePageV2],
) -> Result<(), ()> {
    let mut closure_id: Option<PeerGovernanceClosureIdV2> = None;
    let mut responder_selector: Option<(DeviceId, u32, ManifestId)> = None;
    let mut prior_cursor: Option<GovernanceOpId> = None;
    for (index, page) in pages.iter().enumerate() {
        let unsigned = &page.unsigned;
        let selector = (
            unsigned.responder_device_id,
            unsigned.responder_device_generation,
            unsigned.responder_manifest_id,
        );
        if unsigned.request_id != request.request_id
            || unsigned.request_nonce != request.unsigned.request_nonce
            || unsigned.local_account != request.unsigned.local_account
            || unsigned.peer_account != request.unsigned.peer_account
            || unsigned.target_manifest_id != request.unsigned.target_manifest_id
            || unsigned.initiator_endpoint_id != request.unsigned.initiator_endpoint_id
            || unsigned.responder_endpoint_id != request.unsigned.responder_endpoint_id
            || unsigned.page_index != index as u32
            || closure_id.is_some_and(|expected| expected != unsigned.closure_id)
            || responder_selector.is_some_and(|expected| expected != selector)
            || (index + 1 < pages.len() && unsigned.complete)
            || unsigned.envelopes.len() > usize::from(request.unsigned.limit)
        {
            return Err(());
        }
        if let (Some(cursor), Some(first)) = (
            prior_cursor,
            unsigned
                .envelopes
                .as_slice()
                .first()
                .map(|envelope| envelope.unsigned.governance_op_id),
        ) && first <= cursor
        {
            return Err(());
        }
        closure_id = Some(unsigned.closure_id);
        responder_selector = Some(selector);
        prior_cursor = unsigned.next_cursor;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum PeerGovernanceServiceError {
    #[error("peer-governance application rejected or cannot serve the request")]
    Rejected,
    #[error("peer-governance service produced invalid pagination")]
    InvalidPagination,
}

#[derive(Debug, thiserror::Error)]
pub enum PeerGovernanceClientError {
    #[error(transparent)]
    Connect(#[from] HubConnectError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error(transparent)]
    Body(#[from] hub_core::peer_governance_v2::PeerGovernanceV2Error),
    #[error("peer-governance exchange deadline elapsed")]
    Timeout,
    #[error("peer-governance response pagination is invalid")]
    InvalidPagination,
}
