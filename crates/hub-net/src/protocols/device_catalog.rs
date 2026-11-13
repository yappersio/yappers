use std::future::Future;

#[cfg(test)]
use hub_core::device_catalog::MAX_CATALOG_ENTRY_BYTES;
use hub_core::{
    codec::{WireBody, encode_canonical_body},
    device_catalog::{
        CatalogHubCardRef, CatalogPage, CatalogProfileCardPage, CatalogProfileRevisionPage,
        CatalogProfileRevisions, CatalogRequest, DeviceCatalogBody, MAX_CATALOG_ENTRIES,
        MAX_CATALOG_EXCHANGE_PROFILE_CARD_BYTES, MAX_CATALOG_FRAME_PROFILE_CARD_BYTES,
        MAX_CATALOG_HUB_CARD_BYTES, MAX_CATALOG_HUB_CARDS, MAX_CATALOG_MANIFEST_BYTES,
        MAX_CATALOG_MANIFESTS, MAX_CATALOG_PAGES, MAX_CATALOG_PROFILE_PAGE_ENTRIES,
        MAX_CATALOG_PROFILE_PAGES, MAX_CATALOG_PROFILE_REVISIONS,
        MAX_DEVICE_CATALOG_WIRE_BODY_BYTES, derive_catalog_hub_card_ref,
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
    DEVICE_CATALOG_EXCHANGE_HARD_MAX, FrameIoError, HubBiStream, HubConnectError, HubConnection,
    HubDialer, HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolResourceError, read_frame_with_authority_exchange_admission,
    read_frame_with_authority_exchange_budget, write_frame_until,
};

use super::connection_pool::CONNECTION_IDLE_TIMEOUT;

use crate::resources::STREAM_FINISH_TIMEOUT as FINISH_TIMEOUT;
#[cfg(test)]
const MAX_CATALOG_PAGE_OVERHEAD_BYTES: usize = 16 * 1024;
// A summary has at most 112 non-target bytes: v1 + peer32 + Some(manifest)33
// + ref-count1 (at most 32) + evidence hash32 + record-count3 (at most 100000)
// + canonical-byte-count10 (u64). Targets are bounded across the whole catalog.
#[cfg(test)]
const MAX_CATALOG_SUMMARY_FIXED_BYTES: usize = 112;
// Summary-only CatalogPage: unsigned274 (empty region included) + outer97 =371; catalog envelope7
// (three v1 codes, payload length at most3, absent authority1) + frame header16.
// The page index is at most 3327 (two varint bytes), and the summary count at
// most 1024 (two). Each summary page consumes at least one unique bounded peer.
#[cfg(test)]
const MAX_CATALOG_SUMMARY_FRAME_OVERHEAD_BYTES: usize = 394;
#[cfg(test)]
const MAX_CATALOG_SUMMARY_PAYLOAD_BYTES: usize = 1024 * MAX_CATALOG_SUMMARY_FIXED_BYTES
    + hub_core::device_catalog::MAX_PEER_GOVERNANCE_TARGETS
        * hub_core::ids::GovernanceOpId::BYTE_LEN;
// CatalogIdBody bounds all entries, refs and summaries together at64MiB.
// The referenced manifest/card bodies add at most12MiB. Every legal page
// consumes one unique element; its fixed signed framing/cursors fit768B.
// Add the supported profile population, at most one frame per card and a terminal empty page.
// The response cap and finite exchange deadline cover these same bounds together.
const MAX_CATALOG_FIXED_FRAME_OVERHEAD_BYTES: usize = 768;
const _: () = assert!(
    hub_core::device_catalog::MAX_CATALOG_ID_BODY_BYTES
        + MAX_CATALOG_MANIFEST_BYTES
        + MAX_CATALOG_HUB_CARD_BYTES
        + MAX_CATALOG_EXCHANGE_PROFILE_CARD_BYTES
        + (MAX_CATALOG_PAGES + MAX_CATALOG_PROFILE_PAGES) * MAX_CATALOG_FIXED_FRAME_OVERHEAD_BYTES
        <= MAX_DEVICE_CATALOG_RESPONSE_BYTES
);

/// One contact profile card's canonical bytes, as a catalog page carries it.
pub type CatalogProfileCard =
    hub_core::bounded::BoundedBytes<{ hub_core::limits::PROFILE_CARD_BYTES }>;
pub const MAX_DEVICE_CATALOG_RESPONSE_BYTES: usize =
    hub_core::device_catalog::MAX_CATALOG_ID_BODY_BYTES
        + MAX_CATALOG_MANIFEST_BYTES
        + MAX_CATALOG_HUB_CARD_BYTES
        + MAX_CATALOG_EXCHANGE_PROFILE_CARD_BYTES
        + (MAX_CATALOG_PAGES + MAX_CATALOG_PROFILE_PAGES) * MAX_CATALOG_FIXED_FRAME_OVERHEAD_BYTES;
const MAX_DEVICE_CATALOG_REQUEST_BYTES: u64 = FRAME_HEADER_LEN as u64
    + MAX_DEVICE_CATALOG_WIRE_BODY_BYTES as u64
    + (MAX_CATALOG_PROFILE_REVISIONS * 44 + 4096) as u64
    + AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT;
const MAX_DEVICE_CATALOG_EXCHANGE_BYTES: u64 =
    MAX_DEVICE_CATALOG_REQUEST_BYTES + MAX_DEVICE_CATALOG_RESPONSE_BYTES as u64;
const _: () = assert!(
    MAX_DEVICE_CATALOG_EXCHANGE_BYTES <= hub_core::limits::ARTIFACT_AUTHORITY_SESSION_BYTES as u64
);

pub trait DeviceCatalogService: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: CatalogRequest,
        manifest_authority: ManifestAuthorityCarrier,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> impl Future<Output = Result<Vec<CatalogPage>, DeviceCatalogServiceError>> + Send;

    /// Test round #13: the contact profile cards a sibling asked for with `known`, its cached
    /// revisions; asked only once `handle` admitted `request`. None by default.
    fn contact_profile_cards(
        &self,
        _request: &CatalogRequest,
        _known: &CatalogProfileRevisions,
    ) -> impl Future<Output = Vec<CatalogProfileCard>> + Send {
        async { Vec::new() }
    }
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
        let stream = timeout_at(first_request_deadline, connection.accept_bi())
            .await
            .map_err(|_| {
                AcceptError::from_err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "device catalog stream accept deadline elapsed",
                ))
            })?
            .map_err(AcceptError::from_err)?;
        self.serve_stream(&connection, peer, stream, deadline, first_request_deadline)
            .await?;
        loop {
            match timeout(CONNECTION_IDLE_TIMEOUT, connection.accept_bi()).await {
                Ok(Ok(stream)) => {
                    let deadline = AuthorityExchangeDeadline::start(self.deadline_policy)
                        .map_err(AcceptError::from_err)?;
                    let first_request_deadline = deadline
                        .cumulative_deadline(0, MAX_DEVICE_CATALOG_EXCHANGE_BYTES)
                        .map_err(AcceptError::from_err)?;
                    self.serve_stream(&connection, peer, stream, deadline, first_request_deadline)
                        .await?;
                }
                // A stream past the limit was refused; the connection stays.
                Ok(Err(HubStreamError::Resource(_))) => continue,
                // The client closed the connection: the normal end.
                Ok(Err(_)) => return Ok(()),
                Err(_) => {
                    connection.close(0u8.into(), b"device catalog idle");
                    return Ok(());
                }
            }
        }
    }
}

impl<S: DeviceCatalogService> DeviceCatalogHandler<S> {
    /// Serves one catalog exchange: the request frames, the authority pages, and the response.
    async fn serve_stream(
        &self,
        connection: &HubConnection,
        peer: AuthenticatedTransportPeer,
        mut stream: HubBiStream,
        deadline: AuthorityExchangeDeadline,
        first_request_deadline: Instant,
    ) -> Result<(), AcceptError> {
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
        let mut authority_admission = connection.begin_authority_transfer();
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
        let known_profiles = if request_body.ext.profile_revisions.is_some() {
            let mut revisions = Vec::new();
            loop {
                let body = read_frame_with_authority_exchange_budget(
                    stream.recv_mut(),
                    &[MessageType::DeviceCatalog],
                    request_deadline,
                    request_deadline,
                    deadline,
                    &mut request_budget,
                )
                .await
                .map_err(AcceptError::from_err)?
                .decode::<DeviceCatalogBody>()
                .map_err(AcceptError::from_err)?;
                let page = body
                    .decode_profile_revision_page()
                    .map_err(AcceptError::from_err)?;
                if page.request_id != request.request_id
                    || usize::from(page.page_index)
                        != revisions.len().div_ceil(MAX_CATALOG_PROFILE_PAGE_ENTRIES)
                    || revisions.len() + page.revisions.len() > MAX_CATALOG_PROFILE_REVISIONS
                    || revisions
                        .last()
                        .zip(page.revisions.as_slice().first())
                        .is_some_and(
                            |(last, first): (
                                &hub_core::device_catalog::CatalogProfileRevision,
                                _,
                            )| last.account_id >= first.account_id,
                        )
                    || (!page.complete && page.revisions.len() != MAX_CATALOG_PROFILE_PAGE_ENTRIES)
                {
                    return Err(AcceptError::from_err(
                        DeviceCatalogServiceError::InvalidPagination,
                    ));
                }
                revisions.extend(page.revisions.into_inner());
                if page.complete {
                    break;
                }
            }
            Some(CatalogProfileRevisions::new(revisions).map_err(AcceptError::from_err)?)
        } else {
            None
        };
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
        let cards = match &known_profiles {
            Some(known) => timeout_at(
                service_deadline,
                self.service.contact_profile_cards(&request, known),
            )
            .await
            .unwrap_or_default(),
            None => Vec::new(),
        };
        drop(authority_admission);
        let response = prepare_response(&request, &pages, cards, self.response_frame_limit)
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
        self.fetch_with_profiles(
            endpoint,
            destination,
            request,
            manifest_authority,
            authority_pages,
            None,
        )
        .await
        .map(|(pages, _)| pages)
    }

    /// [`Self::fetch`], also asking for the contact profile cards newer than `known` (test
    /// round #13). A sibling that does not know the request field sends none.
    pub async fn fetch_with_profiles(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        request: &CatalogRequest,
        manifest_authority: &ManifestAuthorityCarrier,
        authority_pages: &[ManifestAuthorityPage],
        known: Option<CatalogProfileRevisions>,
    ) -> Result<(Vec<CatalogPage>, Vec<CatalogProfileCard>), DeviceCatalogClientError> {
        let prepared_request =
            prepare_request(request, manifest_authority, authority_pages, known)?;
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
) -> Result<(Vec<CatalogPage>, Vec<CatalogProfileCard>), DeviceCatalogClientError> {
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
    let mut cards = Vec::new();
    let mut profile_page_index = 0_u16;
    let mut profiles_complete = false;
    let mut profile_bytes = 0_usize;
    let mut sequence = CatalogSequenceState::default();
    loop {
        if pages.len() == MAX_CATALOG_PAGES {
            return Err(DeviceCatalogClientError::InvalidPagination);
        }
        let header_deadline = response_header_deadline(
            pages.is_empty(),
            profile_page_index,
            request_deadline,
            response_deadline,
            deadline,
            response_frame_limit,
        )?;
        let body = read_frame_with_authority_exchange_budget(
            stream.recv_mut(),
            &[MessageType::DeviceCatalog],
            header_deadline,
            response_deadline,
            deadline,
            &mut response_budget,
        )
        .await?
        .decode::<DeviceCatalogBody>()?;
        if !profiles_complete {
            let page = body.decode_profile_card_page()?;
            if page.request_id != request.request_id
                || page.page_index != profile_page_index
                || usize::from(profile_page_index) >= MAX_CATALOG_PROFILE_PAGES
                || cards.len() + page.cards.len() > MAX_CATALOG_PROFILE_REVISIONS
            {
                return Err(DeviceCatalogClientError::InvalidPagination);
            }
            profile_page_index = profile_page_index
                .checked_add(1)
                .ok_or(DeviceCatalogClientError::InvalidPagination)?;
            for card in page.cards.as_slice() {
                profile_bytes += card.len() + 3;
            }
            if profile_bytes > MAX_CATALOG_EXCHANGE_PROFILE_CARD_BYTES {
                return Err(DeviceCatalogClientError::InvalidPagination);
            }
            cards.extend(page.cards.into_inner());
            profiles_complete = page.complete;
            continue;
        }
        let page = body.decode_page()?;
        let complete = page.unsigned.complete;
        sequence
            .consume(request, &page)
            .map_err(|_| DeviceCatalogClientError::InvalidPagination)?;
        pages.push(page);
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
    Ok((pages, cards))
}

fn response_header_deadline(
    catalog_empty: bool,
    profile_pages: u16,
    request_deadline: Instant,
    response_deadline: Instant,
    deadline: AuthorityExchangeDeadline,
    response_frame_limit: usize,
) -> Result<Instant, ProtocolResourceError> {
    if catalog_empty && profile_pages == 0 {
        Ok(request_deadline)
    } else {
        deadline.frame_deadline(
            Instant::now(),
            FRAME_HEADER_LEN as u64,
            response_frame_limit as u64,
            response_deadline,
        )
    }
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
    known_profiles: Option<CatalogProfileRevisions>,
) -> Result<PreparedFrames, DeviceCatalogClientError> {
    if authority.requires_pages() == authority_pages.is_empty() {
        return Err(DeviceCatalogClientError::InvalidAuthority);
    }
    let mut bodies = Vec::with_capacity(1 + authority_pages.len());
    let mut request_body = DeviceCatalogBody::from_request(request, authority.clone())?;
    request_body.ext.profile_revisions = known_profiles.as_ref().map(|_| Default::default());
    bodies.push(encode_body(&request_body)?);
    for page in authority_pages {
        bodies.push(encode_body(
            &DeviceCatalogBody::from_manifest_authority_page(page)?,
        )?);
    }
    if let Some(known) = known_profiles {
        let chunks: Vec<_> = known
            .as_slice()
            .chunks(MAX_CATALOG_PROFILE_PAGE_ENTRIES)
            .collect();
        for index in 0..chunks.len().max(1) {
            let page = CatalogProfileRevisionPage {
                request_id: request.request_id,
                page_index: index as u16,
                complete: index + 1 >= chunks.len(),
                revisions: hub_core::bounded::BoundedVec::new(
                    chunks.get(index).copied().unwrap_or_default().to_vec(),
                )
                .map_err(|_| DeviceCatalogClientError::InvalidPagination)?,
            };
            bodies.push(encode_body(
                &DeviceCatalogBody::from_profile_revision_page(&page)?,
            )?);
        }
    }
    let request_limit = usize::try_from(MAX_DEVICE_CATALOG_REQUEST_BYTES)
        .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
    let wire_bytes =
        admitted_wire_bytes(&bodies, request_limit).map_err(DeviceCatalogClientError::from)?;
    Ok(PreparedFrames { bodies, wire_bytes })
}

/// Encodes `pages`, spreading `cards` over their frames up to
/// [`MAX_CATALOG_FRAME_PROFILE_CARD_BYTES`] each and
/// [`MAX_CATALOG_EXCHANGE_PROFILE_CARD_BYTES`] in all. Cards that do not fit are left out: a
/// contact's own profile push still reaches the sibling.
fn prepare_response(
    request: &CatalogRequest,
    pages: &[CatalogPage],
    cards: Vec<CatalogProfileCard>,
    response_frame_limit: usize,
) -> Result<PreparedFrames, DeviceCatalogServiceError> {
    validate_pages(request, pages)?;
    let mut bodies = prepare_profile_cards(request.request_id, cards)?;
    for page in pages {
        let body = DeviceCatalogBody::from_page(page)
            .map_err(|_| DeviceCatalogServiceError::InvalidPagination)?;
        bodies.push(
            encode_canonical_body(&body)
                .map_err(|_| DeviceCatalogServiceError::InvalidPagination)?,
        );
    }
    let wire_bytes = admitted_wire_bytes(&bodies, response_frame_limit)
        .map_err(|_| DeviceCatalogServiceError::ResponseTooLarge)?;
    Ok(PreparedFrames { bodies, wire_bytes })
}

fn prepare_profile_cards(
    request_id: hub_core::ids::CatalogRequestId,
    cards: Vec<CatalogProfileCard>,
) -> Result<Vec<Vec<u8>>, DeviceCatalogServiceError> {
    if cards.len() > MAX_CATALOG_PROFILE_REVISIONS {
        return Err(DeviceCatalogServiceError::ResponseTooLarge);
    }
    let mut cards = cards.into_iter().peekable();
    let mut exchange_card_bytes = 0_usize;
    let mut bodies = Vec::new();
    loop {
        let (mut frame, mut frame_bytes) = (Vec::new(), 0_usize);
        while let Some(card) = cards.peek() {
            // A card's bytes plus its length prefix.
            let len = card.len() + 3;
            if exchange_card_bytes + len > MAX_CATALOG_EXCHANGE_PROFILE_CARD_BYTES {
                return Err(DeviceCatalogServiceError::ResponseTooLarge);
            }
            if frame_bytes + len > MAX_CATALOG_FRAME_PROFILE_CARD_BYTES
                || frame.len() == MAX_CATALOG_PROFILE_PAGE_ENTRIES
            {
                break;
            }
            frame_bytes += len;
            exchange_card_bytes += len;
            frame.extend(cards.next());
        }
        let complete = cards.peek().is_none();
        if frame.is_empty() && !complete {
            return Err(DeviceCatalogServiceError::ResponseTooLarge);
        }
        let page = CatalogProfileCardPage {
            request_id,
            page_index: bodies.len() as u16,
            complete,
            cards: hub_core::bounded::BoundedVec::new(frame)
                .map_err(|_| DeviceCatalogServiceError::ResponseTooLarge)?,
        };
        let body = DeviceCatalogBody::from_profile_card_page(&page)
            .map_err(|_| DeviceCatalogServiceError::InvalidPagination)?;
        bodies.push(
            encode_canonical_body(&body)
                .map_err(|_| DeviceCatalogServiceError::InvalidPagination)?,
        );
        if complete {
            break;
        }
    }
    Ok(bodies)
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

/// Exchange-local state: each received page is consumed once, without cloning or
/// revalidating the already accepted prefix.
#[derive(Default)]
struct CatalogSequenceState {
    catalog_id: Option<CatalogId>,
    prior_cursor: Option<DocumentId>,
    prior_manifest_cursor: Option<hub_core::device_catalog::CatalogManifestRef>,
    prior_hub_card_cursor: Option<CatalogHubCardRef>,
    total_entries: usize,
    total_manifests: usize,
    total_hub_cards: usize,
    total_manifest_bytes: usize,
    total_hub_card_bytes: usize,
    entries_started: bool,
    hub_cards_started: bool,
    data_started: bool,
    last_peer: Option<hub_core::ids::AccountId>,
    total_summaries: usize,
    total_targets: usize,
    page_count: usize,
    complete: bool,
    #[cfg(test)]
    pages_examined: usize,
    #[cfg(test)]
    summaries_examined: usize,
}

impl CatalogSequenceState {
    fn consume(&mut self, request: &CatalogRequest, page: &CatalogPage) -> Result<(), ()> {
        #[cfg(test)]
        {
            self.pages_examined += 1;
        }
        let unsigned = &page.unsigned;
        unsigned.validate_shape().map_err(|_| ())?;
        if self.complete || self.page_count == MAX_CATALOG_PAGES {
            return Err(());
        }
        if self.data_started && !unsigned.peer_governance_summaries.is_empty() {
            return Err(());
        }
        for summary in unsigned.peer_governance_summaries.as_slice() {
            #[cfg(test)]
            {
                self.summaries_examined += 1;
            }
            if self
                .last_peer
                .is_some_and(|last| last >= summary.peer_account)
            {
                return Err(());
            }
            self.total_summaries = self
                .total_summaries
                .checked_add(1)
                .filter(|count| *count <= hub_core::device_catalog::MAX_CATALOG_PEERS)
                .ok_or(())?;
            self.total_targets = self
                .total_targets
                .checked_add(summary.target_governance_op_ids.len())
                .filter(|count| *count <= hub_core::device_catalog::MAX_PEER_GOVERNANCE_TARGETS)
                .ok_or(())?;
            self.last_peer = Some(summary.peer_account);
        }
        if unsigned.request_id != request.request_id
            || unsigned.request_nonce != request.unsigned.request_nonce
            || unsigned.account_id != request.unsigned.account_id
            || unsigned.initiator_endpoint_id != request.unsigned.initiator_endpoint_id
            || unsigned.responder_endpoint_id != request.unsigned.responder_endpoint_id
            || unsigned.page_index != self.page_count as u32
            || self
                .catalog_id
                .is_some_and(|expected| expected != unsigned.catalog_id)
        {
            return Err(());
        }
        if unsigned.entries.len() > usize::from(request.unsigned.limit)
            || unsigned.manifests.len() > usize::from(request.unsigned.limit)
            || unsigned.hub_cards.len() > usize::from(request.unsigned.limit)
            || ((self.hub_cards_started || self.entries_started) && !unsigned.manifests.is_empty())
            || (self.entries_started && !unsigned.hub_cards.is_empty())
        {
            return Err(());
        }
        self.hub_cards_started |= !unsigned.hub_cards.is_empty();
        self.entries_started |= !unsigned.entries.is_empty();
        self.total_entries = self
            .total_entries
            .checked_add(unsigned.entries.len())
            .filter(|count| *count <= MAX_CATALOG_ENTRIES)
            .ok_or(())?;
        self.total_manifests = self
            .total_manifests
            .checked_add(unsigned.manifests.len())
            .filter(|count| *count <= MAX_CATALOG_MANIFESTS)
            .ok_or(())?;
        self.total_hub_cards = self
            .total_hub_cards
            .checked_add(unsigned.hub_cards.len())
            .filter(|count| *count <= MAX_CATALOG_HUB_CARDS)
            .ok_or(())?;
        for manifest in unsigned.manifests.as_slice() {
            self.total_manifest_bytes = self
                .total_manifest_bytes
                .checked_add(encode_canonical_body(manifest).map_err(|_| ())?.len())
                .filter(|bytes| *bytes <= MAX_CATALOG_MANIFEST_BYTES)
                .ok_or(())?;
        }
        for card in unsigned.hub_cards.as_slice() {
            self.total_hub_card_bytes = self
                .total_hub_card_bytes
                .checked_add(encode_canonical_body(card).map_err(|_| ())?.len())
                .filter(|bytes| *bytes <= MAX_CATALOG_HUB_CARD_BYTES)
                .ok_or(())?;
        }
        if let (Some(cursor), Some(first)) = (
            self.prior_cursor,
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
            self.prior_hub_card_cursor,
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
            self.prior_manifest_cursor,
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
        self.catalog_id = Some(unsigned.catalog_id);
        self.prior_cursor = unsigned.next_cursor;
        self.prior_manifest_cursor = unsigned.next_manifest_cursor;
        self.prior_hub_card_cursor = unsigned.next_hub_card_cursor;

        self.data_started |= !unsigned.entries.is_empty()
            || !unsigned.manifests.is_empty()
            || !unsigned.hub_cards.is_empty();
        self.page_count += 1;
        self.complete = unsigned.complete;
        Ok(())
    }
}

fn validate_page_sequence(request: &CatalogRequest, pages: &[CatalogPage]) -> Result<(), ()> {
    let mut sequence = CatalogSequenceState::default();
    for page in pages {
        sequence.consume(request, page)?;
    }
    Ok(())
}
#[derive(Debug, thiserror::Error)]
pub enum DeviceCatalogServiceError {
    #[error("device catalog application rejected the request")]
    Rejected,
    #[error("device catalog requester's account manifest is not this device's current one")]
    ManifestNotCurrent,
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
        device_catalog::{
            CatalogEntry, CatalogPageUnsigned, CatalogRequestUnsigned, derive_catalog_page_id,
        },
        device_sync::SyncHeads,
        document::SyncDocumentDescriptor,
        governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
        hub_card::{HubCard, HubCardUnsigned},
        ids::{AccountId, CatalogPageId, CatalogRequestId, DeviceId, IrohEndpointId, ManifestId},
        wire::{
            CatalogRequestNonce, DocumentKind, Ed25519PublicKey, Ed25519Signature, WireVersion,
        },
    };

    use super::*;

    #[tokio::test]
    async fn profile_pages_after_the_first_use_the_response_deadline() {
        let deadline = AuthorityExchangeDeadline::start(production_deadline_policy()).unwrap();
        let now = Instant::now();
        let expired_request = now - std::time::Duration::from_secs(1);
        let response = now + std::time::Duration::from_secs(30);
        assert_eq!(
            response_header_deadline(
                true,
                0,
                expired_request,
                response,
                deadline,
                MAX_DEVICE_CATALOG_RESPONSE_BYTES
            )
            .unwrap(),
            expired_request
        );
        // Profiles can occupy many frames before the first regular catalog page. A large
        // response must keep progressing after the first-response/request allowance expires.
        let next = response_header_deadline(
            true,
            1,
            expired_request,
            response,
            deadline,
            MAX_DEVICE_CATALOG_RESPONSE_BYTES,
        )
        .unwrap();
        assert!(next > now && next <= response);
    }

    #[test]
    fn three_thousand_profile_cards_page_without_catalog_padding() {
        use hub_core::{
            domain::ProfileDisplayName,
            ids::AccountId,
            profile_card::{ProfileCard, ProfileCardUnsigned},
            wire::Ed25519PublicKey,
        };
        let cards: Vec<_> = (1..=3_000_u32)
            .map(|n| {
                let mut account = [0; 32];
                account[..4].copy_from_slice(&n.to_be_bytes());
                let card = ProfileCard {
                    version: WireVersion::new(),
                    device_signature: Ed25519Signature::from_bytes([7; 64]),
                    unsigned: ProfileCardUnsigned {
                        version: WireVersion::new(),
                        account_id: AccountId::from_bytes(account),
                        manifest_id: ManifestId::from_bytes([2; 32]),
                        manifest_generation: 1,
                        signer_device_id: DeviceId::from_bytes([3; 32]),
                        signer_device_generation: 1,
                        signer_public_key: Ed25519PublicKey::from_bytes([4; 32]),
                        profile_revision: 1,
                        display_name: ProfileDisplayName::new(format!("Friend {n}")).unwrap(),
                        about: None,
                        status: None,
                        issued_at_ms: 1,
                        ext: Default::default(),
                    },
                };
                CatalogProfileCard::new(encode_canonical_body(&card).unwrap()).unwrap()
            })
            .collect();
        let id = CatalogRequestId::from_bytes([1; 32]);
        let frames = prepare_profile_cards(id, cards.clone()).unwrap();
        assert!(frames.len() > 1);
        let mut received = Vec::new();
        for (index, bytes) in frames.iter().enumerate() {
            let body = hub_core::codec::decode_canonical_body::<DeviceCatalogBody>(bytes).unwrap();
            let page = body.decode_profile_card_page().unwrap();
            assert_eq!(page.request_id, id);
            assert_eq!(usize::from(page.page_index), index);
            assert_eq!(page.complete, index + 1 == frames.len());
            assert!(page.cards.len() <= MAX_CATALOG_PROFILE_PAGE_ENTRIES);
            received.extend(page.cards.into_inner());
        }
        assert_eq!(received, cards);
    }

    #[test]
    fn maximal_summary_frame_has_the_derived_fixed_overhead() {
        use hub_core::device_catalog::{PeerGovernanceSummary, derive_catalog_page_id};
        let summaries: Vec<_> = (0_u16..1024)
            .map(|index| {
                let mut peer = [0x80; 32];
                peer[..2].copy_from_slice(&index.to_be_bytes());
                PeerGovernanceSummary {
                    version: WireVersion::new(),
                    peer_account: AccountId::from_bytes(peer),
                    target_manifest_id: Some(ManifestId::from_bytes([2; 32])),
                    target_governance_op_ids: hub_core::governance::GovernanceRefs::new(
                        (1..=4)
                            .map(|marker| hub_core::ids::GovernanceOpId::from_bytes([marker; 32]))
                            .collect(),
                    )
                    .unwrap(),
                    evidence_set_hash: hub_core::ids::PeerGovernanceEvidenceSetHash::from_bytes(
                        [3; 32],
                    ),
                    record_count: hub_core::peer_governance::MAX_PEER_GOVERNANCE_RECORDS as u64,
                    canonical_bytes: u64::MAX,
                }
            })
            .collect();
        let payload_bytes = summaries
            .iter()
            .map(|summary| encode_canonical_body(summary).unwrap().len())
            .sum::<usize>();
        assert_eq!(payload_bytes, MAX_CATALOG_SUMMARY_PAYLOAD_BYTES);
        let mut unsigned = CatalogPageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: CatalogRequestId::from_bytes([4; 32]),
            request_nonce: CatalogRequestNonce::from_bytes([5; 32]),
            account_id: AccountId::from_bytes([1; 32]),
            responder_device_id: DeviceId::from_bytes([6; 32]),
            responder_device_generation: u32::MAX,
            responder_manifest_id: ManifestId::from_bytes([7; 32]),
            initiator_endpoint_id: IrohEndpointId::from_bytes([8; 32]),
            responder_endpoint_id: IrohEndpointId::from_bytes([9; 32]),
            catalog_id: CatalogId::from_bytes([10; 32]),
            page_index: 0,
            entries: BoundedVec::new(vec![]).unwrap(),
            manifests: BoundedVec::new(vec![]).unwrap(),
            hub_cards: BoundedVec::new(vec![]).unwrap(),
            peer_governance_summaries: BoundedVec::new(summaries).unwrap(),
            next_cursor: None,
            next_manifest_cursor: None,
            next_hub_card_cursor: None,
            complete: true,
        };
        for index in [0, (MAX_CATALOG_PAGES - 1) as u32] {
            // Independently maximize the signed page fields, including its
            // two-byte index. Sequence validation still enforces the global prefix.
            unsigned.page_index = index;
            let page = CatalogPage {
                version: WireVersion::new(),
                page_id: derive_catalog_page_id(&unsigned).unwrap(),
                unsigned: unsigned.clone(),
                responder_signature: Ed25519Signature::from_bytes([11; 64]),
            };
            let frame =
                hub_core::codec::encode_wire_frame(&DeviceCatalogBody::from_page(&page).unwrap())
                    .unwrap();
            assert!(
                frame.len() - payload_bytes <= MAX_CATALOG_SUMMARY_FRAME_OVERHEAD_BYTES,
                "actual signed catalog envelope/frame overhead: {}",
                frame.len() - payload_bytes
            );
        }
        // Exercise actual encoded signed data framing, not a copied overhead
        // constant: maximal legal document head count and a populated cursor.
        let id_body = DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(unsigned.account_id)).unwrap(),
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: u32::MAX,
        };
        let entry = CatalogEntry {
            version: WireVersion::new(),
            document_id: hub_core::governance::derive_document_id(&id_body).unwrap(),
            descriptor: SyncDocumentDescriptor::account(id_body),
            heads: SyncHeads::new(
                (0..hub_core::limits::DOCUMENT_SYNC_HEADS)
                    .map(|index| {
                        let mut head = [0u8; 32];
                        head[..8].copy_from_slice(&(index as u64).to_be_bytes());
                        head
                    })
                    .collect(),
            )
            .unwrap(),
        };
        let data_bytes = encode_canonical_body(&entry).unwrap().len();
        unsigned.entries = BoundedVec::new(vec![entry.clone()]).unwrap();
        unsigned.peer_governance_summaries = BoundedVec::new(vec![]).unwrap();
        unsigned.next_cursor = Some(entry.document_id);
        unsigned.complete = false;
        let page = CatalogPage {
            version: WireVersion::new(),
            page_id: derive_catalog_page_id(&unsigned).unwrap(),
            unsigned,
            responder_signature: Ed25519Signature::from_bytes([11; 64]),
        };
        let framed =
            hub_core::codec::encode_wire_frame(&DeviceCatalogBody::from_page(&page).unwrap())
                .unwrap();
        assert!(
            framed.len() - data_bytes <= MAX_CATALOG_FIXED_FRAME_OVERHEAD_BYTES,
            "actual maximal signed data framing overhead {}",
            framed.len() - data_bytes
        );
        let old_response = 1536 * MAX_CATALOG_ENTRY_BYTES
            + MAX_CATALOG_MANIFEST_BYTES
            + MAX_CATALOG_HUB_CARD_BYTES
            + (1 + 1536
                + MAX_CATALOG_MANIFESTS
                + hub_core::device_catalog::CATALOG_HUB_CARDS_PER_EXCHANGE)
                * (FRAME_HEADER_LEN + MAX_CATALOG_PAGE_OVERHEAD_BYTES);
        assert!(
            MAX_DEVICE_CATALOG_RESPONSE_BYTES >= old_response,
            "every formerly admitted aggregate response remains within the byte cap"
        );
        assert_eq!(
            MAX_DEVICE_CATALOG_RESPONSE_BYTES,
            hub_core::device_catalog::MAX_CATALOG_ID_BODY_BYTES
                + MAX_CATALOG_MANIFEST_BYTES
                + MAX_CATALOG_HUB_CARD_BYTES
                + MAX_CATALOG_EXCHANGE_PROFILE_CARD_BYTES
                + (MAX_CATALOG_PAGES + MAX_CATALOG_PROFILE_PAGES)
                    * MAX_CATALOG_FIXED_FRAME_OVERHEAD_BYTES
        );
    }

    #[test]
    fn leading_summary_prefix_is_checked_before_accepting_more_pages() {
        use hub_core::device_catalog::{PeerGovernanceSummary, derive_catalog_page_id};
        let account = AccountId::from_bytes([1; 32]);
        let request = CatalogRequest {
            version: WireVersion::new(),
            request_id: CatalogRequestId::from_bytes([2; 32]),
            unsigned: CatalogRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: account,
                requester_device_id: DeviceId::from_bytes([3; 32]),
                requester_device_generation: 1,
                requester_manifest_id: ManifestId::from_bytes([4; 32]),
                initiator_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
                responder_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
                request_nonce: CatalogRequestNonce::from_bytes([7; 32]),
                known_catalog_id: None,
                limit: 256,
            },
            device_signature: Ed25519Signature::from_bytes([8; 64]),
        };
        let mut pages = Vec::new();
        for index in 0..2 {
            let summary = PeerGovernanceSummary {
                version: WireVersion::new(),
                peer_account: AccountId::from_bytes([10 + index; 32]),
                target_manifest_id: None,
                target_governance_op_ids: hub_core::governance::GovernanceRefs::new(vec![])
                    .unwrap(),
                evidence_set_hash: hub_core::ids::PeerGovernanceEvidenceSetHash::from_bytes(
                    [9; 32],
                ),
                record_count: 0,
                canonical_bytes: 0,
            };
            let unsigned = CatalogPageUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                account_id: account,
                responder_device_id: DeviceId::from_bytes([12; 32]),
                responder_device_generation: 1,
                responder_manifest_id: ManifestId::from_bytes([4; 32]),
                initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
                responder_endpoint_id: request.unsigned.responder_endpoint_id,
                catalog_id: CatalogId::from_bytes([9; 32]),
                page_index: index as u32,
                entries: BoundedVec::new(vec![]).unwrap(),
                manifests: BoundedVec::new(vec![]).unwrap(),
                hub_cards: BoundedVec::new(vec![]).unwrap(),
                peer_governance_summaries: BoundedVec::new(vec![summary]).unwrap(),
                next_cursor: None,
                next_manifest_cursor: None,
                next_hub_card_cursor: None,
                complete: index == 1,
            };
            pages.push(CatalogPage {
                version: WireVersion::new(),
                page_id: derive_catalog_page_id(&unsigned).unwrap(),
                unsigned,
                responder_signature: Ed25519Signature::from_bytes([13; 64]),
            });
        }
        assert_eq!(validate_page_sequence(&request, &pages[..1]), Ok(()));
        assert_eq!(validate_page_sequence(&request, &pages), Ok(()));
        for count in [128, 512] {
            let mut state = CatalogSequenceState::default();
            for index in 0..count {
                let mut frame = pages[0].clone();
                let mut key = [0x80; 32];
                key[..2].copy_from_slice(&(index as u16).to_be_bytes());
                let mut summary = frame.unsigned.peer_governance_summaries.as_slice()[0].clone();
                summary.peer_account = AccountId::from_bytes(key);
                frame.unsigned.peer_governance_summaries = BoundedVec::new(vec![summary]).unwrap();
                frame.unsigned.page_index = index as u32;
                frame.unsigned.complete = index + 1 == count;
                frame.page_id = derive_catalog_page_id(&frame.unsigned).unwrap();
                state.consume(&request, &frame).unwrap();
                assert_eq!(
                    state.pages_examined,
                    index + 1,
                    "receiving one more frame must examine only that page"
                );
                assert_eq!(
                    state.summaries_examined,
                    index + 1,
                    "one-peer pages must never rescan or clone prior summaries"
                );
            }
            assert_eq!(state.page_count, count);
            assert_eq!(state.total_summaries, count);
            assert!(state.complete);
            assert!(
                state.consume(&request, &pages[0]).is_err(),
                "a completed response cannot accept another page"
            );
        }
        let mut duplicate = pages.clone();
        duplicate[1].unsigned.peer_governance_summaries =
            duplicate[0].unsigned.peer_governance_summaries.clone();
        assert!(validate_page_sequence(&request, &duplicate).is_err());
        let mut empty = pages.clone();
        empty[0].unsigned.peer_governance_summaries = BoundedVec::new(vec![]).unwrap();
        assert!(validate_page_sequence(&request, &empty).is_err());
        let mut cursor = pages.clone();
        cursor[0].unsigned.next_cursor = Some(DocumentId::from_bytes([9; 32]));
        assert!(validate_page_sequence(&request, &cursor).is_err());
    }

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
        // The retained catalog at maximum entry size is subject to the
        // encoded-byte cap.
        let payload_limit = MAX_CATALOG_ENTRIES * MAX_CATALOG_ENTRY_BYTES
            + MAX_CATALOG_MANIFEST_BYTES
            + MAX_CATALOG_HUB_CARD_BYTES;
        assert!(payload_limit > MAX_DEVICE_CATALOG_RESPONSE_BYTES);
        assert_eq!(
            reserve_wire_bytes(0, payload_limit, MAX_DEVICE_CATALOG_RESPONSE_BYTES).unwrap_err(),
            ProtocolResourceError::AuthorityExchangeByteLimit
        );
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
                ext: Default::default(),
                version: WireVersion::new(),
                account_id,
                requester_device_id: DeviceId::from_bytes([3; 32]),
                requester_device_generation: 1,
                requester_manifest_id: ManifestId::from_bytes([4; 32]),
                initiator_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
                responder_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
                request_nonce: CatalogRequestNonce::from_bytes([7; 32]),
                known_catalog_id: None,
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
                        ext: Default::default(),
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

    fn hub_card_fixture(index: u32) -> HubCard {
        let mut account = [0_u8; 32];
        account[..4].copy_from_slice(&index.to_be_bytes());
        let mut device = [0_u8; 32];
        device[..4].copy_from_slice(&index.to_be_bytes());
        HubCard {
            version: WireVersion::new(),
            unsigned: HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: AccountId::from_bytes(account),
                rotation_epoch: 1,
                signer_device_id: DeviceId::from_bytes(device),
                signer_device_generation: 1,
                signer_public_key: Ed25519PublicKey::from_bytes([7; 32]),
                iroh_endpoint_id: IrohEndpointId::from_bytes(device),
                route: None,
                manifest_id: ManifestId::from_bytes([9; 32]),
                manifest_generation: 1,
                inline_manifest_proof: None,
            },
            device_signature: Ed25519Signature::from_bytes([11; 64]),
        }
    }

    fn hub_card_pages(request: &CatalogRequest, total: u32) -> Vec<CatalogPage> {
        let cards: Vec<_> = (1..=total).map(hub_card_fixture).collect();
        let catalog_id = CatalogId::from_bytes([0x55; 32]);
        cards
            .chunks(256)
            .enumerate()
            .map(|(index, chunk)| {
                let complete = (index + 1) * 256 >= cards.len();
                let unsigned = CatalogPageUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    request_id: request.request_id,
                    request_nonce: request.unsigned.request_nonce,
                    account_id: request.unsigned.account_id,
                    responder_device_id: DeviceId::from_bytes([0x21; 32]),
                    responder_device_generation: 1,
                    responder_manifest_id: ManifestId::from_bytes([0x22; 32]),
                    initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
                    responder_endpoint_id: request.unsigned.responder_endpoint_id,
                    catalog_id,
                    page_index: index as u32,
                    entries: BoundedVec::new(Vec::new()).unwrap(),
                    manifests: BoundedVec::new(Vec::new()).unwrap(),
                    hub_cards: BoundedVec::new(chunk.to_vec()).unwrap(),
                    peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                    next_cursor: None,
                    next_manifest_cursor: None,
                    next_hub_card_cursor: (!complete)
                        .then(|| derive_catalog_hub_card_ref(chunk.last().unwrap()).unwrap()),
                    complete,
                };
                CatalogPage {
                    version: WireVersion::new(),
                    page_id: derive_catalog_page_id(&unsigned).unwrap(),
                    unsigned,
                    responder_signature: Ed25519Signature::from_bytes([0x23; 64]),
                }
            })
            .collect()
    }

    #[test]
    fn hub_card_pages_accept_513_cards_and_refuse_4097() {
        let request = CatalogRequest {
            version: WireVersion::new(),
            request_id: CatalogRequestId::from_bytes([0x31; 32]),
            unsigned: CatalogRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: AccountId::from_bytes([0xEE; 32]),
                requester_device_id: DeviceId::from_bytes([0x32; 32]),
                requester_device_generation: 1,
                requester_manifest_id: ManifestId::from_bytes([0x33; 32]),
                initiator_endpoint_id: IrohEndpointId::from_bytes([0x34; 32]),
                responder_endpoint_id: IrohEndpointId::from_bytes([0x35; 32]),
                request_nonce: CatalogRequestNonce::from_bytes([0x36; 32]),
                known_catalog_id: None,
                limit: 256,
            },
            device_signature: Ed25519Signature::from_bytes([0x37; 64]),
        };
        assert_eq!(
            validate_page_sequence(&request, &hub_card_pages(&request, 513)),
            Ok(())
        );
        assert_eq!(
            validate_page_sequence(&request, &hub_card_pages(&request, 4_097)),
            Err(())
        );
    }
}
