use std::{future::Future, time::Duration};

use hub_core::{
    codec::encode_canonical_body,
    device_catalog::{
        CatalogHubCardRef, CatalogPage, CatalogRequest, DeviceCatalogBody, MAX_CATALOG_ENTRIES,
        MAX_CATALOG_HUB_CARD_BYTES, MAX_CATALOG_HUB_CARDS, MAX_CATALOG_MANIFEST_BYTES,
        MAX_CATALOG_MANIFESTS, derive_catalog_hub_card_ref,
    },
    ids::{CatalogId, DocumentId},
    manifest_authority::{ManifestAuthorityCarrier, ManifestAuthorityPage},
    message::MessageType,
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
const MAX_CATALOG_PAGES: usize =
    1 + MAX_CATALOG_ENTRIES + MAX_CATALOG_MANIFESTS + MAX_CATALOG_HUB_CARDS;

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
        let mut stream =
            tokio::time::timeout(self.limits.connection_timeout, connection.accept_bi())
                .await
                .map_err(|_| {
                    AcceptError::from_err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "device catalog stream accept deadline elapsed",
                    ))
                })?
                .map_err(AcceptError::from_err)?;
        let request_body = read_frame(
            stream.recv_mut(),
            &[MessageType::DeviceCatalog],
            self.limits.frame_read_timeout,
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
        let authority_pages = tokio::time::timeout(
            manifest_authority_exchange_timeout(self.limits, &manifest_authority),
            read_inbound_authority_pages(
                &mut stream,
                &manifest_authority,
                &mut authority_admission,
            ),
        )
        .await
        .map_err(|_| AcceptError::from_err(DeviceCatalogServiceError::Rejected))?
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
            let body = DeviceCatalogBody::from_page(&page).map_err(AcceptError::from_err)?;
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
        manifest_authority: &ManifestAuthorityCarrier,
        authority_pages: &[ManifestAuthorityPage],
    ) -> Result<Vec<CatalogPage>, DeviceCatalogClientError> {
        let connection = self.dialer.connect(endpoint, destination).await?;
        let result = match tokio::time::timeout(
            manifest_authority_exchange_timeout(self.dialer.limits(), manifest_authority),
            exchange_catalog(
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
    manifest_authority: &ManifestAuthorityCarrier,
    authority_pages: &[ManifestAuthorityPage],
    limits: ProtocolLimits,
) -> Result<Vec<CatalogPage>, DeviceCatalogClientError> {
    let mut stream = connection.open_bi().await?;
    if manifest_authority.requires_pages() == authority_pages.is_empty() {
        return Err(DeviceCatalogClientError::InvalidAuthority);
    }
    let request_body = DeviceCatalogBody::from_request(request, manifest_authority.clone())?;
    write_wire_body(stream.send_mut(), &request_body, limits.frame_write_timeout).await?;
    for page in authority_pages {
        let body = DeviceCatalogBody::from_manifest_authority_page(page)?;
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
        if pages.len() == MAX_CATALOG_PAGES {
            return Err(DeviceCatalogClientError::InvalidPagination);
        }
        let page = read_frame(
            stream.recv_mut(),
            &[MessageType::DeviceCatalog],
            if pages.is_empty() {
                first_response_timeout
            } else {
                limits.frame_read_timeout
            },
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
            &[MessageType::DeviceCatalog],
            AUTHORITY_PAGE_FRAME_TIMEOUT,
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
