use std::{future::Future, time::Duration};

use hub_core::{
    ids::{DeviceId, GovernanceOpId, ManifestId, PeerGovernanceClosureId},
    manifest_authority::{ManifestAuthorityCarrier, ManifestAuthorityPage},
    message::MessageType,
    peer_governance::MAX_PEER_GOVERNANCE_RECORDS,
    peer_governance_exchange::{PeerGovernanceBody, PeerGovernancePage, PeerGovernanceRequest},
};
use iroh::protocol::AcceptError;

use crate::resources::AUTHORITY_PAGE_FRAME_TIMEOUT;
use crate::{
    AuthenticatedTransportPeer, AuthorityTransferPermit, FrameIoError, HubConnectError,
    HubConnection, HubDialer, HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint,
    IrohEndpointAddr, ProtocolLimits, manifest_authority_exchange_timeout, read_frame,
    read_frame_with_authority_admission, write_wire_body,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PEER_GOVERNANCE_PAGES: usize = MAX_PEER_GOVERNANCE_RECORDS;

pub trait PeerGovernanceService: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: PeerGovernanceRequest,
        manifest_authority: ManifestAuthorityCarrier,
        authority_pages: Vec<ManifestAuthorityPage>,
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
        let mut stream =
            tokio::time::timeout(self.limits.connection_timeout, connection.accept_bi())
                .await
                .map_err(|_| {
                    AcceptError::from_err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "peer governance stream accept deadline elapsed",
                    ))
                })?
                .map_err(AcceptError::from_err)?;
        let request_body = read_frame(
            stream.recv_mut(),
            &[MessageType::PeerGovernance],
            self.limits.frame_read_timeout,
        )
        .await
        .map_err(AcceptError::from_err)?
        .decode::<PeerGovernanceBody>()
        .map_err(AcceptError::from_err)?;
        let manifest_authority = request_body
            .manifest_authority
            .clone()
            .ok_or_else(|| AcceptError::from_err(PeerGovernanceServiceError::Rejected))?;
        let request = request_body
            .decode_request()
            .map_err(AcceptError::from_err)?;
        if request.unsigned.initiator_endpoint_id != peer.endpoint_id() {
            return Err(AcceptError::from_err(
                PeerGovernanceServiceError::EndpointMismatch,
            ));
        }
        let mut authority_admission = connection.authority_transfer_resources().begin_transfer();
        let authority_pages = tokio::time::timeout(
            manifest_authority_exchange_timeout(self.limits, &manifest_authority),
            read_inbound_authority_pages(
                &mut stream,
                &manifest_authority,
                &mut authority_admission,
            ),
        )
        .await
        .map_err(|_| AcceptError::from_err(PeerGovernanceServiceError::Rejected))?
        .map_err(AcceptError::from_err)?;
        stream
            .require_request_end(FINISH_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)?;
        let pages = self
            .service
            .handle(peer, request.clone(), manifest_authority, authority_pages)
            .await
            .map_err(AcceptError::from_err)?;
        drop(authority_admission);
        validate_pages(&request, &pages).map_err(AcceptError::from_err)?;
        for page in pages {
            let body = PeerGovernanceBody::from_page(&page).map_err(AcceptError::from_err)?;
            write_wire_body(stream.send_mut(), &body, self.limits.frame_write_timeout)
                .await
                .map_err(AcceptError::from_err)?;
        }
        stream
            .finish_response(FINISH_TIMEOUT)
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
        manifest_authority: &ManifestAuthorityCarrier,
        authority_pages: &[ManifestAuthorityPage],
    ) -> Result<Vec<PeerGovernancePage>, PeerGovernanceClientError> {
        let connection = self.dialer.connect(endpoint, destination).await?;
        let result = match tokio::time::timeout(
            manifest_authority_exchange_timeout(self.dialer.limits(), manifest_authority),
            exchange_governance(
                &connection,
                request,
                manifest_authority,
                authority_pages,
                self.dialer.limits(),
            ),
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
    manifest_authority: &ManifestAuthorityCarrier,
    authority_pages: &[ManifestAuthorityPage],
    limits: ProtocolLimits,
) -> Result<Vec<PeerGovernancePage>, PeerGovernanceClientError> {
    let mut stream = connection.open_bi().await?;
    if manifest_authority.requires_pages() == authority_pages.is_empty() {
        return Err(PeerGovernanceClientError::InvalidAuthority);
    }
    let request_body = PeerGovernanceBody::from_request(request, manifest_authority.clone())?;
    write_wire_body(stream.send_mut(), &request_body, limits.frame_write_timeout).await?;
    for page in authority_pages {
        let body = PeerGovernanceBody::from_manifest_authority_page(page)?;
        write_wire_body(stream.send_mut(), &body, AUTHORITY_PAGE_FRAME_TIMEOUT).await?;
    }
    stream.finish_request()?;
    let mut pages = Vec::new();
    let first_response_timeout = if authority_pages.is_empty() {
        limits.frame_read_timeout
    } else {
        limits.connection_timeout
    };
    loop {
        if pages.len() == MAX_PEER_GOVERNANCE_PAGES {
            return Err(PeerGovernanceClientError::InvalidPagination);
        }
        let page = read_frame(
            stream.recv_mut(),
            &[MessageType::PeerGovernance],
            if pages.is_empty() {
                first_response_timeout
            } else {
                limits.frame_read_timeout
            },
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
    stream.require_response_end(FINISH_TIMEOUT).await?;
    Ok(pages)
}

async fn read_inbound_authority_pages(
    stream: &mut crate::HubBiStream,
    authority: &ManifestAuthorityCarrier,
    admission: &mut AuthorityTransferPermit,
) -> Result<Vec<ManifestAuthorityPage>, FrameIoError> {
    if !authority.requires_pages() {
        return Ok(Vec::new());
    }
    let mut reader = super::friend_request::ManifestAuthorityPageReader::new(authority)?;
    let mut pages = Vec::new();
    loop {
        let body = read_frame_with_authority_admission(
            stream.recv_mut(),
            &[MessageType::PeerGovernance],
            AUTHORITY_PAGE_FRAME_TIMEOUT,
            admission,
        )
        .await?
        .decode::<PeerGovernanceBody>()?;
        let page = body.decode_manifest_authority_page().map_err(|_| {
            FrameIoError::Canonical(hub_core::codec::CanonicalWireError::InvalidShape {
                body_name: "peer-governance-manifest-authority-page-v1",
                error: hub_core::codec::CanonicalShapeError::new("invalid manifest authority page"),
            })
        })?;
        let complete = reader.accept(&page)?;
        pages.push(page);
        if complete {
            hub_core::manifest_authority::assemble_manifest_authority_pages(authority, &pages)
                .map_err(|_| {
                    FrameIoError::Canonical(hub_core::codec::CanonicalWireError::InvalidShape {
                        body_name: "peer-governance-manifest-authority-page-v1",
                        error: hub_core::codec::CanonicalShapeError::new(
                            "invalid manifest authority page",
                        ),
                    })
                })?;
            return Ok(pages);
        }
    }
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
    #[error("peer-governance manifest authority pages do not match carrier")]
    InvalidAuthority,
    #[error("peer-governance exchange deadline elapsed")]
    Timeout,
    #[error("peer-governance response pagination is invalid")]
    InvalidPagination,
}
