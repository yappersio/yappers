use std::{future::Future, time::Duration};

use hub_core::{
    codec::encode_canonical_body,
    frame::FRAME_HEADER_LEN,
    friend::{FriendDecisionBody, FriendRequestBody, ReceiptBody},
    governance::RootGovernanceEnvelope,
    hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES,
    manifest_authority::{
        MAX_MANIFEST_AUTHORITY_PAGES, ManifestAuthorityCarrier, ManifestAuthorityPage,
    },
    message::MessageType,
};
use iroh::protocol::AcceptError;

use crate::resources::{AUTHORITY_PAGE_FRAME_TIMEOUT, AUTHORITY_TRANSFER_HARD_MAX};
use crate::{
    AuthenticatedTransportPeer, AuthorityTransferPermit, FrameIoError, HubConnectError,
    HubConnection, HubConnectionEvents, HubDialer, HubProtocol, HubProtocolHandler, HubStreamError,
    HubTransportDiagnosticEvent, HubTransportDiagnosticEvents, IrohEndpoint, IrohEndpointAddr,
    ProtocolLimits, read_frame, read_frame_with_authority_admission, write_wire_body,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_MANIFEST_AUTHORITY_PAGE_SESSION_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FriendControlBody {
    Request(FriendRequestBody),
    Decision(FriendDecisionBody),
}

impl FriendControlBody {
    #[must_use]
    pub const fn authority(&self) -> &ManifestAuthorityCarrier {
        match self {
            Self::Request(body) => &body.sender_manifest_governance_proof,
            Self::Decision(body) => &body.sender_manifest_governance_proof,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FriendReceipt {
    pub body: ReceiptBody,
    pub authority_pages: Vec<ManifestAuthorityPage>,
}

#[derive(Clone, Debug)]
pub struct FriendRequestClient {
    dialer: HubDialer,
}

impl FriendRequestClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendRequest),
        }
    }

    #[must_use]
    pub fn with_connection_events(connection_events: HubConnectionEvents) -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::FriendRequest)
                .with_connection_events(connection_events),
        }
    }

    pub async fn send(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        body: &FriendControlBody,
    ) -> Result<FriendReceipt, FriendRequestClientError> {
        self.send_with_authority_pages(endpoint, destination, body, &[])
            .await
    }

    pub async fn send_with_authority_pages(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        body: &FriendControlBody,
        authority_pages: &[ManifestAuthorityPage],
    ) -> Result<FriendReceipt, FriendRequestClientError> {
        let connection = self.dialer.connect(endpoint, destination).await?;
        let result = match tokio::time::timeout(
            friend_request_exchange_timeout(self.dialer.limits()),
            exchange_friend_control(&connection, body, authority_pages, self.dialer.limits()),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(FriendRequestClientError::Timeout),
        };
        connection.close(0u8.into(), b"friend control complete");
        result
    }
}

impl Default for FriendRequestClient {
    fn default() -> Self {
        Self::new()
    }
}

async fn exchange_friend_control(
    connection: &HubConnection,
    body: &FriendControlBody,
    authority_pages: &[ManifestAuthorityPage],
    limits: ProtocolLimits,
) -> Result<FriendReceipt, FriendRequestClientError> {
    let mut stream = tokio::time::timeout(limits.connection_timeout, connection.open_bi())
        .await
        .map_err(|_| FriendRequestClientError::Timeout)??;
    match body {
        FriendControlBody::Request(body) => {
            write_wire_body(stream.send_mut(), body, limits.frame_write_timeout).await?;
        }
        FriendControlBody::Decision(body) => {
            write_wire_body(stream.send_mut(), body, limits.frame_write_timeout).await?;
        }
    }
    write_authority_pages(&mut stream, body.authority(), authority_pages).await?;
    stream.finish_request()?;
    let body: ReceiptBody = read_frame(
        stream.recv_mut(),
        &[MessageType::Receipt],
        limits.connection_timeout,
    )
    .await?
    .decode()?;
    let authority_pages =
        read_authority_pages(&mut stream, &body.receiver_manifest_governance_proof).await?;
    stream.require_response_end(FINISH_TIMEOUT).await?;
    Ok(FriendReceipt {
        body,
        authority_pages,
    })
}

const fn friend_request_exchange_timeout(_: ProtocolLimits) -> Duration {
    AUTHORITY_TRANSFER_HARD_MAX
}

#[derive(Debug, thiserror::Error)]
pub enum FriendRequestClientError {
    #[error(transparent)]
    Connect(#[from] HubConnectError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error("friend control exchange deadline elapsed")]
    Timeout,
}

pub trait FriendRequestService: Send + Sync + std::fmt::Debug + 'static {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBody,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> impl Future<Output = Result<FriendReceipt, FriendRequestServiceError>> + Send;
}

#[derive(Debug)]
pub struct FriendRequestHandler<S> {
    service: S,
    limits: ProtocolLimits,
    diagnostics: Option<HubTransportDiagnosticEvents>,
}

impl<S> FriendRequestHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(crate::HubProtocol::FriendRequest),
            diagnostics: None,
        }
    }

    #[must_use]
    pub fn with_diagnostics(mut self, diagnostics: HubTransportDiagnosticEvents) -> Self {
        self.diagnostics = Some(diagnostics);
        self
    }

    fn emit(&self, event: HubTransportDiagnosticEvent) {
        if let Some(diagnostics) = &self.diagnostics {
            diagnostics.emit(event);
        }
    }
}

impl<S: FriendRequestService> HubProtocolHandler for FriendRequestHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let mut stream = match tokio::time::timeout(
            self.limits.frame_read_timeout,
            connection.accept_bi(),
        )
        .await
        {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => {
                self.emit(HubTransportDiagnosticEvent::transport_error(
                    HubProtocol::FriendRequest,
                ));
                return Err(AcceptError::from_err(error));
            }
            Err(_) => {
                let error = FrameIoError::ReadTimeout;
                self.emit(HubTransportDiagnosticEvent::frame_error(
                    HubProtocol::FriendRequest,
                    &error,
                    0,
                ));
                return Err(AcceptError::from_err(error));
            }
        };
        let frame = match read_frame(
            stream.recv_mut(),
            &[MessageType::FriendRequest, MessageType::FriendDecision],
            self.limits.frame_read_timeout,
        )
        .await
        {
            Ok(frame) => frame,
            Err(error) => {
                self.emit(HubTransportDiagnosticEvent::frame_error(
                    HubProtocol::FriendRequest,
                    &error,
                    0,
                ));
                return Err(AcceptError::from_err(error));
            }
        };
        let byte_count = u64::try_from(frame.body().len()).unwrap_or(u64::MAX);
        let body = match frame.header().message_type() {
            MessageType::FriendRequest => match frame.decode() {
                Ok(body) => FriendControlBody::Request(body),
                Err(error) => {
                    self.emit(HubTransportDiagnosticEvent::frame_error(
                        HubProtocol::FriendRequest,
                        &error,
                        byte_count,
                    ));
                    return Err(AcceptError::from_err(error));
                }
            },
            MessageType::FriendDecision => match frame.decode() {
                Ok(body) => FriendControlBody::Decision(body),
                Err(error) => {
                    self.emit(HubTransportDiagnosticEvent::frame_error(
                        HubProtocol::FriendRequest,
                        &error,
                        byte_count,
                    ));
                    return Err(AcceptError::from_err(error));
                }
            },
            _ => {
                self.emit(HubTransportDiagnosticEvent {
                    protocol: HubProtocol::FriendRequest,
                    outcome: crate::HubTransportDiagnosticOutcome::Malformed,
                    byte_count,
                });
                return Err(AcceptError::from_err(
                    FriendRequestServiceError::WrongMessage,
                ));
            }
        };
        let mut authority_admission = connection.authority_transfer_resources().begin_transfer();
        let authority_pages =
            read_inbound_authority_pages(&mut stream, body.authority(), &mut authority_admission)
                .await
                .map_err(AcceptError::from_err)?;
        stream
            .require_request_end(FINISH_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)?;
        let receipt = self
            .service
            .handle(peer, body, authority_pages)
            .await
            .map_err(AcceptError::from_err)?;
        drop(authority_admission);
        write_wire_body(
            stream.send_mut(),
            &receipt.body,
            self.limits.frame_write_timeout,
        )
        .await
        .map_err(AcceptError::from_err)?;
        write_authority_pages(
            &mut stream,
            &receipt.body.receiver_manifest_governance_proof,
            &receipt.authority_pages,
        )
        .await
        .map_err(AcceptError::from_err)?;
        stream
            .finish_response(FINISH_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)
    }
}

pub(crate) async fn read_authority_pages(
    stream: &mut crate::HubBiStream,
    authority: &ManifestAuthorityCarrier,
) -> Result<Vec<ManifestAuthorityPage>, FrameIoError> {
    if !authority.requires_pages() {
        return Ok(Vec::new());
    }
    let mut reader = ManifestAuthorityPageReader::new(authority)?;
    let mut pages = Vec::new();
    loop {
        reader.ensure_next_page_admissible()?;
        let page: ManifestAuthorityPage =
            crate::read_wire_body(stream.recv_mut(), AUTHORITY_PAGE_FRAME_TIMEOUT).await?;
        let complete = reader.accept(&page)?;
        pages.push(page);
        if complete {
            hub_core::manifest_authority::assemble_manifest_authority_pages(authority, &pages)
                .map_err(|_| invalid_authority_pages())?;
            return Ok(pages);
        }
    }
}

pub(crate) async fn read_inbound_authority_pages(
    stream: &mut crate::HubBiStream,
    authority: &ManifestAuthorityCarrier,
    admission: &mut AuthorityTransferPermit,
) -> Result<Vec<ManifestAuthorityPage>, FrameIoError> {
    if !authority.requires_pages() {
        return Ok(Vec::new());
    }
    let mut reader = ManifestAuthorityPageReader::new(authority)?;
    let mut pages = Vec::new();
    loop {
        reader.ensure_next_page_admissible()?;
        let page: ManifestAuthorityPage = read_frame_with_authority_admission(
            stream.recv_mut(),
            &[MessageType::ManifestAuthority],
            AUTHORITY_PAGE_FRAME_TIMEOUT,
            admission,
        )
        .await?
        .decode()?;
        let complete = reader.accept(&page)?;
        pages.push(page);
        if complete {
            hub_core::manifest_authority::assemble_manifest_authority_pages(authority, &pages)
                .map_err(|_| invalid_authority_pages())?;
            return Ok(pages);
        }
    }
}

pub(crate) struct ManifestAuthorityPageReader<'a> {
    authority: &'a ManifestAuthorityCarrier,
    page_index: u32,
    record_count: usize,
    closure_bytes: usize,
    session_bytes: usize,
    prior_cursor: Option<hub_core::ids::GovernanceOpId>,
    complete: bool,
}

impl<'a> ManifestAuthorityPageReader<'a> {
    pub(crate) fn new(authority: &'a ManifestAuthorityCarrier) -> Result<Self, FrameIoError> {
        authority
            .validate_shape()
            .map_err(|_| invalid_authority_pages())?;
        Ok(Self {
            authority,
            page_index: 0,
            record_count: 0,
            closure_bytes: 0,
            session_bytes: 0,
            prior_cursor: None,
            complete: false,
        })
    }

    pub(crate) fn accept(&mut self, page: &ManifestAuthorityPage) -> Result<bool, FrameIoError> {
        if self.complete || self.page_index as usize >= MAX_MANIFEST_AUTHORITY_PAGES {
            return Err(invalid_authority_pages());
        }
        page.validate_shape()
            .map_err(|_| invalid_authority_pages())?;
        let commitment = &self.authority.binding.unsigned.commitment;
        if page.binding_id != self.authority.binding.binding_id
            || page.commitment != *commitment
            || page.page_index != self.page_index
        {
            return Err(invalid_authority_pages());
        }
        let first = page
            .envelopes
            .as_slice()
            .first()
            .expect("validated authority page is non-empty")
            .unsigned
            .governance_op_id;
        if self.prior_cursor.is_some_and(|cursor| cursor >= first) {
            return Err(invalid_authority_pages());
        }
        let record_count = self
            .record_count
            .checked_add(page.envelopes.len())
            .filter(|count| *count <= commitment.operation_count as usize)
            .ok_or_else(invalid_authority_pages)?;
        let closure_bytes = reserve_authority_closure_bytes(
            self.closure_bytes,
            page.envelopes.as_slice(),
            commitment.aggregate_closure_byte_count as usize,
        )?;
        let session_bytes =
            reserve_authority_session_bytes(self.session_bytes, authority_page_frame_bytes(page)?)?;
        let exact_claims = record_count == commitment.operation_count as usize
            && closure_bytes == commitment.aggregate_closure_byte_count as usize;
        if page.complete != exact_claims {
            return Err(invalid_authority_pages());
        }

        self.page_index = self
            .page_index
            .checked_add(1)
            .ok_or_else(invalid_authority_pages)?;
        self.record_count = record_count;
        self.closure_bytes = closure_bytes;
        self.session_bytes = session_bytes;
        self.prior_cursor = page.next_cursor;
        self.complete = page.complete;
        Ok(self.complete)
    }

    pub(crate) fn ensure_next_page_admissible(&self) -> Result<(), FrameIoError> {
        let commitment = &self.authority.binding.unsigned.commitment;
        if self.complete
            || self.page_index as usize >= MAX_MANIFEST_AUTHORITY_PAGES
            || self.record_count >= commitment.operation_count as usize
            || self.closure_bytes >= commitment.aggregate_closure_byte_count as usize
            || self.closure_bytes >= MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES
            || self.session_bytes >= MAX_MANIFEST_AUTHORITY_PAGE_SESSION_BYTES
        {
            Err(invalid_authority_pages())
        } else {
            Ok(())
        }
    }
}

fn reserve_authority_closure_bytes(
    current: usize,
    envelopes: &[RootGovernanceEnvelope],
    claimed: usize,
) -> Result<usize, FrameIoError> {
    envelopes.iter().try_fold(current, |total, envelope| {
        let encoded = encode_canonical_body(envelope).map_err(FrameIoError::Canonical)?;
        total
            .checked_add(encoded.len())
            .filter(|next| {
                *next <= claimed
                    && *next <= MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES
            })
            .ok_or_else(invalid_authority_pages)
    })
}

fn authority_page_frame_bytes(page: &ManifestAuthorityPage) -> Result<usize, FrameIoError> {
    FRAME_HEADER_LEN
        .checked_add(
            encode_canonical_body(page)
                .map_err(FrameIoError::Canonical)?
                .len(),
        )
        .ok_or_else(invalid_authority_pages)
}

fn reserve_authority_session_bytes(
    current: usize,
    additional: usize,
) -> Result<usize, FrameIoError> {
    current
        .checked_add(additional)
        .filter(|total| *total <= MAX_MANIFEST_AUTHORITY_PAGE_SESSION_BYTES)
        .ok_or_else(invalid_authority_pages)
}

pub(crate) async fn write_authority_pages(
    stream: &mut crate::HubBiStream,
    authority: &ManifestAuthorityCarrier,
    pages: &[ManifestAuthorityPage],
) -> Result<(), FrameIoError> {
    if authority.requires_pages() == pages.is_empty() {
        return Err(invalid_authority_pages());
    }
    for page in pages {
        write_wire_body(stream.send_mut(), page, AUTHORITY_PAGE_FRAME_TIMEOUT).await?;
    }
    Ok(())
}

fn invalid_authority_pages() -> FrameIoError {
    FrameIoError::Canonical(hub_core::codec::CanonicalWireError::InvalidShape {
        body_name: "manifest-authority-pages-v1",
        error: hub_core::codec::CanonicalShapeError::new(
            "manifest authority pages do not match carrier",
        ),
    })
}

#[cfg(test)]
mod authority_page_tests {
    use std::time::Duration;

    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        codec::encode_canonical_body,
        governance::{
            DeviceRevokedPayload, GovernanceOpIdBody, GovernanceRefs, RootGovernanceEnvelope,
            RootGovernanceUnsigned, derive_governance_op_id,
        },
        ids::{AccountId, DeviceId, ManifestId, PacketId},
        manifest_authority::{
            ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
            ManifestAuthorityCommitment, ManifestAuthorityPage, ManifestAuthorityPageEnvelopes,
            ManifestAuthoritySubject, derive_manifest_authority_binding_id,
            derive_manifest_authority_evidence_set_hash,
        },
        wire::{Ed25519Signature, GovernanceActionKind, WireVersion},
    };

    use crate::{HubProtocol, ProtocolLimits, resources::AUTHORITY_TRANSFER_HARD_MAX};

    use super::{
        MAX_MANIFEST_AUTHORITY_PAGE_SESSION_BYTES, ManifestAuthorityPageReader,
        friend_request_exchange_timeout,
    };
    use hub_core::manifest_authority::MAX_MANIFEST_AUTHORITY_PAGES;

    const ACCOUNT: AccountId = AccountId::from_bytes([1; 32]);
    const DEVICE: DeviceId = DeviceId::from_bytes([2; 32]);
    const MANIFEST: ManifestId = ManifestId::from_bytes([3; 32]);

    fn envelope() -> RootGovernanceEnvelope {
        let payload = DeviceRevokedPayload {
            version: WireVersion::new(),
            device_id: DEVICE,
            device_generation: 1,
            frozen_seq: 0,
            frozen_head: None,
        };
        let id_body = GovernanceOpIdBody {
            version: WireVersion::new(),
            account_id: ACCOUNT,
            parents: BoundedVec::new(Vec::new()).unwrap(),
            logical_height: 0,
            action_kind: GovernanceActionKind::REVOKE,
            action_schema_version: 1,
            action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        RootGovernanceEnvelope {
            version: WireVersion::new(),
            unsigned: RootGovernanceUnsigned {
                version: WireVersion::new(),
                governance_op_id: derive_governance_op_id(&id_body).unwrap(),
                id_body,
            },
            root_signature: Ed25519Signature::from_bytes([4; 64]),
        }
    }

    fn carrier_and_page() -> (ManifestAuthorityCarrier, ManifestAuthorityPage) {
        let envelope = envelope();
        let commitment = ManifestAuthorityCommitment {
            version: WireVersion::new(),
            account_id: ACCOUNT,
            target_manifest_id: MANIFEST,
            target_manifest_generation: 1,
            target_governance_heads: GovernanceRefs::new(vec![envelope.unsigned.governance_op_id])
                .unwrap(),
            evidence_set_hash: derive_manifest_authority_evidence_set_hash(
                ACCOUNT,
                std::slice::from_ref(&envelope),
            )
            .unwrap(),
            operation_count: 1,
            aggregate_closure_byte_count: encode_canonical_body(&envelope).unwrap().len() as u32,
        };
        let unsigned = ManifestAuthorityBindingUnsigned {
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::Packet(PacketId::from_bytes([5; 32])),
            signer_device_id: DEVICE,
            signer_device_generation: 1,
            commitment: commitment.clone(),
        };
        let binding = ManifestAuthorityBinding {
            version: WireVersion::new(),
            binding_id: derive_manifest_authority_binding_id(&unsigned).unwrap(),
            unsigned,
            device_signature: Ed25519Signature::from_bytes([6; 64]),
        };
        let carrier = ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: binding.clone(),
            inline_manifest_proof: None,
        };
        let page = ManifestAuthorityPage {
            version: WireVersion::new(),
            binding_id: binding.binding_id,
            commitment,
            page_index: 0,
            envelopes: ManifestAuthorityPageEnvelopes::new(vec![envelope]).unwrap(),
            next_cursor: None,
            complete: true,
        };
        (carrier, page)
    }

    #[test]
    fn pairing_authority_page_reader_rejects_malformed_selector_before_progress() {
        let (carrier, mut page) = carrier_and_page();
        page.binding_id = hub_core::ids::ManifestAuthorityBindingId::from_bytes([7; 32]);
        let mut reader = ManifestAuthorityPageReader::new(&carrier).unwrap();

        assert!(reader.accept(&page).is_err());
        assert_eq!(reader.record_count, 0);
        assert_eq!(reader.closure_bytes, 0);
        assert_eq!(reader.session_bytes, 0);
    }

    #[test]
    fn authority_page_reader_accepts_exact_closure() {
        let (carrier, page) = carrier_and_page();
        let mut reader = ManifestAuthorityPageReader::new(&carrier).unwrap();

        assert!(reader.accept(&page).unwrap());
        assert_eq!(reader.record_count, 1);
        assert!(reader.closure_bytes > 0);
        assert!(reader.session_bytes > reader.closure_bytes);
    }

    #[test]
    fn pairing_authority_page_reader_rejects_over_budget_before_progress() {
        let (carrier, page) = carrier_and_page();
        let mut reader = ManifestAuthorityPageReader::new(&carrier).unwrap();
        reader.session_bytes = MAX_MANIFEST_AUTHORITY_PAGE_SESSION_BYTES;

        assert!(reader.accept(&page).is_err());
        assert_eq!(reader.record_count, 0);
        assert_eq!(reader.closure_bytes, 0);
        assert_eq!(
            reader.session_bytes,
            MAX_MANIFEST_AUTHORITY_PAGE_SESSION_BYTES
        );
    }

    #[test]
    fn authority_page_reader_rejects_page_cap_before_buffering() {
        let (carrier, page) = carrier_and_page();
        let mut reader = ManifestAuthorityPageReader::new(&carrier).unwrap();
        reader.page_index = MAX_MANIFEST_AUTHORITY_PAGES as u32;

        assert!(reader.accept(&page).is_err());
        assert_eq!(reader.record_count, 0);
        assert_eq!(reader.closure_bytes, 0);
        assert_eq!(reader.session_bytes, 0);
    }

    #[test]
    fn paged_friend_exchange_uses_hard_cap_and_legacy_receipt_deadline() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::FriendRequest);

        assert_eq!(
            friend_request_exchange_timeout(limits),
            AUTHORITY_TRANSFER_HARD_MAX
        );
        assert_eq!(limits.connection_timeout, Duration::from_secs(125));
        assert_eq!(limits.frame_read_timeout, Duration::from_secs(15));
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FriendRequestServiceError {
    #[error("friend request handler received an invalid message type")]
    WrongMessage,
    #[error("friend request application rejected the request: {0}")]
    Rejected(&'static str),
}
