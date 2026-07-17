use std::{future::Future, time::Duration};

use hub_core::{
    ids::{DeviceId, GovernanceOpId, ManifestId, PeerGovernanceClosureId},
    message::MessageType,
    peer_governance::MAX_PEER_GOVERNANCE_RECORDS,
    peer_governance_exchange::{PeerGovernanceBody, PeerGovernancePage, PeerGovernanceRequest},
};
use iroh::protocol::AcceptError;

use crate::{
    AuthenticatedTransportPeer, FrameIoError, HubConnectError, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolLimits, read_frame, write_wire_body,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PEER_GOVERNANCE_PAGES: usize = MAX_PEER_GOVERNANCE_RECORDS;

pub trait PeerGovernanceService: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: PeerGovernanceRequest,
    ) -> impl Future<Output = Result<Vec<PeerGovernancePage>, PeerGovernanceServiceError>> + Send;
}

#[derive(Debug)]
pub struct PeerGovernanceHandler<S> {
    service: S,
    limits: ProtocolLimits,
}

impl<S> PeerGovernanceHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(HubProtocol::PeerGovernance),
        }
    }
}

impl<S: PeerGovernanceService> HubProtocolHandler for PeerGovernanceHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(AcceptError::from_err)?;
        let request = read_frame(
            stream.recv_mut(),
            &[MessageType::PeerGovernance],
            self.limits.frame_read_timeout,
        )
        .await
        .map_err(AcceptError::from_err)?
        .decode::<PeerGovernanceBody>()
        .map_err(AcceptError::from_err)?
        .decode_request()
        .map_err(AcceptError::from_err)?;
        if request.unsigned.initiator_endpoint_id != peer.endpoint_id() {
            return Err(AcceptError::from_err(
                PeerGovernanceServiceError::EndpointMismatch,
            ));
        }
        let pages = self
            .service
            .handle(peer, request.clone())
            .await
            .map_err(AcceptError::from_err)?;
        validate_pages(&request, &pages).map_err(AcceptError::from_err)?;
        for page in pages {
            let body = PeerGovernanceBody::from_page(&page).map_err(AcceptError::from_err)?;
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
pub struct PeerGovernanceClient {
    dialer: HubDialer,
}

impl PeerGovernanceClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::PeerGovernance),
        }
    }

    pub async fn fetch(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &PeerGovernanceRequest,
    ) -> Result<Vec<PeerGovernancePage>, PeerGovernanceClientError> {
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

impl Default for PeerGovernanceClient {
    fn default() -> Self {
        Self::new()
    }
}

async fn exchange_governance(
    connection: &HubConnection,
    request: &PeerGovernanceRequest,
    limits: ProtocolLimits,
) -> Result<Vec<PeerGovernancePage>, PeerGovernanceClientError> {
    let mut stream = connection.open_bi().await?;
    let request_body = PeerGovernanceBody::from_request(request)?;
    write_wire_body(stream.send_mut(), &request_body, limits.frame_write_timeout).await?;
    let mut pages = Vec::new();
    loop {
        if pages.len() == MAX_PEER_GOVERNANCE_PAGES {
            return Err(PeerGovernanceClientError::InvalidPagination);
        }
        let page = read_frame(
            stream.recv_mut(),
            &[MessageType::PeerGovernance],
            limits.frame_read_timeout,
        )
        .await?
        .decode::<PeerGovernanceBody>()?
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
    request: &PeerGovernanceRequest,
    pages: &[PeerGovernancePage],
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
    request: &PeerGovernanceRequest,
    pages: &[PeerGovernancePage],
) -> Result<(), ()> {
    let mut closure_id: Option<PeerGovernanceClosureId> = None;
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
    #[error("peer-governance initiator EndpointId does not match the connection")]
    EndpointMismatch,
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
    Body(#[from] hub_core::peer_governance_exchange::PeerGovernanceExchangeError),
    #[error("peer-governance exchange deadline elapsed")]
    Timeout,
    #[error("peer-governance response pagination is invalid")]
    InvalidPagination,
}
