use std::{future::Future, time::Duration};

use hub_core::{
    account_governance::{
        AccountGovernancePage, AccountGovernanceRequest,
        MAX_ACCOUNT_GOVERNANCE_EVIDENCE_BODY_BYTES, MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS,
        assemble_account_governance_pages,
    },
    codec::encode_canonical_body,
    control::{PairingBody, PairingControlError},
    ids::{IrohEndpointId, PairingSessionId},
    message::MessageType,
    pairing::{
        PairingAuthorizationProposal, PairingAuthorizationRequest, PairingConfirmation,
        PairingPreAuthorizationTranscript, PairingSessionSecret,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapConfirmation, PairingBootstrapEnvelope,
    },
    wire::{PairingCarrierKind, PairingConfirmationRole},
};
use hub_crypto::{
    CryptoError, DeviceEncryptionKey, EntropySource, PAIRING_EXPORTER_LABEL, PairingExporterSecret,
    VerifiedPairingAuthorizationProposal, open_pairing_bootstrap_confirmation,
    open_pairing_confirmation, pairing_exporter_context, seal_pairing_bootstrap,
    seal_pairing_confirmation, verify_account_governance_request_signature,
    verify_pairing_authorization_proposal,
};
use iroh::protocol::AcceptError;
use zeroize::Zeroizing;

use crate::{
    AuthenticatedTransportPeer, FrameIoError, HubConnectError, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint, IrohEndpointAddr,
    ProtocolLimits, read_frame, write_wire_body,
};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
const EXPORTER_BYTES: usize = 32;
const MAX_BOOTSTRAP_GOVERNANCE_PAGES: usize = 256;

/// Application boundary for QR-secret verification and initiator confirmation.
///
/// `peer` and `exporter_secret` belong to the exact authenticated Iroh
/// connection carrying `transcript` and `approver_confirmation`.
pub trait PairingService: Send + Sync + std::fmt::Debug + 'static {
    type Pending: Send + 'static;

    fn prepare(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: PairingPreAuthorizationTranscript,
        exporter_secret: PairingExporterSecret,
        approver_confirmation: PairingConfirmation,
    ) -> impl Future<Output = Result<PreparedPairingResponse<Self::Pending>, PairingServiceError>> + Send;

    fn finalize(
        &self,
        pending: Self::Pending,
        delivery: PairingResponseDelivery,
    ) -> Result<(), PairingServiceError>;

    /// Returns a proposal only when `request` matches a completed, unexpired
    /// application handoff for this exact authenticated approver peer.
    fn authorization_proposal(
        &self,
        peer: AuthenticatedTransportPeer,
        request: PairingAuthorizationRequest,
    ) -> impl Future<Output = Result<PairingAuthorizationProposal, PairingServiceError>> + Send;
}

/// Application boundary for reconnect bootstrap, durable quarantine install,
/// and reverse confirmation sealing.
pub trait PairingBootstrapService: PairingService {
    type BootstrapPending: Send + 'static;

    fn bootstrap_transcript(
        &self,
        peer: AuthenticatedTransportPeer,
        session_id: PairingSessionId,
    ) -> impl Future<Output = Result<PairingPreAuthorizationTranscript, PairingServiceError>> + Send;

    fn prepare_bootstrap(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: PairingPreAuthorizationTranscript,
        exporter_secret: PairingExporterSecret,
        envelope: PairingBootstrapEnvelope,
    ) -> impl Future<
        Output = Result<PreparedPairingBootstrap<Self::BootstrapPending>, PairingServiceError>,
    > + Send;

    fn verify_bootstrap_pages(
        &self,
        pending: &mut Self::BootstrapPending,
        pages: Vec<AccountGovernancePage>,
    ) -> impl Future<Output = Result<(), PairingServiceError>> + Send;

    /// Atomically installs verified quarantine state. After `Ok`, delivery
    /// failure must never reopen a pre-install handoff.
    fn install_bootstrap(
        &self,
        pending: &mut Self::BootstrapPending,
    ) -> Result<(), PairingServiceError>;

    /// Seals reverse confirmation only after durable installation succeeds.
    fn prepare_bootstrap_confirmation(
        &self,
        pending: &mut Self::BootstrapPending,
    ) -> impl Future<Output = Result<PairingBootstrapConfirmation, PairingServiceError>> + Send;

    fn finalize_bootstrap(
        &self,
        pending: Self::BootstrapPending,
        delivery: PairingBootstrapDelivery,
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingBootstrapDelivery {
    FailedBeforeInstall,
    FailedAfterInstall,
    Acknowledged,
}

pub struct PreparedPairingBootstrap<P> {
    request: AccountGovernanceRequest,
    bundle: PairingBootstrapBundle,
    pending: P,
}

impl<P> PreparedPairingBootstrap<P> {
    #[must_use]
    pub fn new(
        request: AccountGovernanceRequest,
        bundle: PairingBootstrapBundle,
        pending: P,
    ) -> Self {
        Self {
            request,
            bundle,
            pending,
        }
    }

    fn into_parts(self) -> (AccountGovernanceRequest, PairingBootstrapBundle, P) {
        (self.request, self.bundle, self.pending)
    }
}

impl<P> std::fmt::Debug for PreparedPairingBootstrap<P> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedPairingBootstrap")
            .field("request", &self.request)
            .field("bundle", &"[REDACTED]")
            .field("pending", &"[REDACTED]")
            .finish()
    }
}

pub trait PairingGovernanceProvider: Send + Sync {
    fn governance_pages(
        &self,
        request: &AccountGovernanceRequest,
    ) -> impl Future<Output = Option<Vec<AccountGovernancePage>>> + Send;
}

pub struct PreparedPairingResponse<P> {
    confirmation: PairingConfirmation,
    pending: P,
}

impl<P> PreparedPairingResponse<P> {
    #[must_use]
    pub fn new(confirmation: PairingConfirmation, pending: P) -> Self {
        Self {
            confirmation,
            pending,
        }
    }

    fn into_parts(self) -> (PairingConfirmation, P) {
        (self.confirmation, self.pending)
    }
}

impl<P> std::fmt::Debug for PreparedPairingResponse<P> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedPairingResponse")
            .field("confirmation", &"[REDACTED]")
            .field("pending", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingResponseDelivery {
    Acknowledged,
    Failed,
}

#[derive(Debug)]
pub struct PairingHandler<S> {
    service: S,
    limits: ProtocolLimits,
}

impl<S> PairingHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(HubProtocol::Pairing),
        }
    }

    #[must_use]
    pub fn with_recovery<R>(
        self,
        local_endpoint_id: iroh::EndpointId,
        recovery_service: R,
    ) -> super::pairing_dispatch::PairingCombinedHandler<S, R> {
        super::pairing_dispatch::PairingCombinedHandler::new(
            local_endpoint_id,
            self.service,
            recovery_service,
        )
    }
}

impl<S: PairingBootstrapService> HubProtocolHandler for PairingHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let result = tokio::time::timeout(
            self.limits.connection_timeout,
            handle_pairing(&connection, &self.service, self.limits),
        )
        .await
        .map_err(|_| AcceptError::from_err(PairingServiceError::Timeout))?;
        result.map_err(AcceptError::from_err)
    }
}

async fn handle_pairing<S: PairingBootstrapService>(
    connection: &HubConnection,
    service: &S,
    limits: ProtocolLimits,
) -> Result<(), PairingServiceError> {
    let peer = AuthenticatedTransportPeer::from_connection(connection);
    let mut stream = connection.accept_bi().await?;
    let first = read_pairing_body(&mut stream, limits).await?;
    handle_pairing_from_first(connection, peer, stream, first, service, limits).await
}

pub(super) async fn handle_pairing_from_first<S: PairingBootstrapService>(
    connection: &HubConnection,
    peer: AuthenticatedTransportPeer,
    mut stream: crate::HubBiStream,
    first: PairingBody,
    service: &S,
    limits: ProtocolLimits,
) -> Result<(), PairingServiceError> {
    if first.control_kind == PairingCarrierKind::AUTHORIZATION_REQUEST {
        return handle_authorization_reconnect(peer, stream, first, service, limits).await;
    }
    if first.control_kind == PairingCarrierKind::BOOTSTRAP_ENVELOPE {
        return handle_bootstrap_reconnect(connection, peer, stream, first, service, limits).await;
    }
    let transcript = first.decode_pre_authorization()?;
    transcript.validate_shape()?;

    if peer.endpoint_id() != transcript.challenge.approver_endpoint_id {
        return Err(PairingServiceError::AuthenticatedPeerMismatch);
    }

    let approver_confirmation = read_pairing_body(&mut stream, limits)
        .await?
        .decode_confirmation_for(&transcript)?;
    if approver_confirmation.role != PairingConfirmationRole::APPROVER {
        return Err(PairingServiceError::UnexpectedConfirmationRole);
    }
    let exporter_secret = export_pairing_secret(connection, &transcript)?;
    let prepared = service
        .prepare(
            peer,
            transcript.clone(),
            exporter_secret,
            approver_confirmation,
        )
        .await?;
    let (initiator_confirmation, pending) = prepared.into_parts();
    let mut pending = PendingFinalize::new(service, pending);
    write_pairing_response(&mut stream, &transcript, &initiator_confirmation, limits).await?;
    read_pairing_body(&mut stream, limits)
        .await?
        .decode_completion_for(&transcript, &initiator_confirmation)?;
    stream.require_request_end(FINISH_TIMEOUT).await?;
    stream.finish_response(FINISH_TIMEOUT).await?;
    pending.acknowledge()?;
    Ok(())
}

async fn handle_bootstrap_reconnect<S: PairingBootstrapService>(
    connection: &HubConnection,
    peer: AuthenticatedTransportPeer,
    mut stream: crate::HubBiStream,
    envelope_body: PairingBody,
    service: &S,
    limits: ProtocolLimits,
) -> Result<(), PairingServiceError> {
    let transcript = service
        .bootstrap_transcript(peer, envelope_body.session_id)
        .await?;
    transcript.validate_shape()?;
    if envelope_body.session_id != transcript.offer.session_id
        || peer.endpoint_id() != transcript.challenge.approver_endpoint_id
    {
        return Err(PairingServiceError::AuthenticatedPeerMismatch);
    }
    let envelope = envelope_body.decode_bootstrap_envelope_for(&transcript)?;
    let exporter_secret = export_pairing_secret(connection, &transcript)?;
    let prepared = service
        .prepare_bootstrap(peer, transcript.clone(), exporter_secret, envelope.clone())
        .await?;
    let (request, bundle, pending) = prepared.into_parts();
    let mut pending = PendingBootstrap::new(service, pending);
    let request_body = PairingBody::from_account_governance_request_for_bootstrap(
        &transcript,
        &envelope,
        &bundle,
        &request,
    )?;
    write_wire_body(stream.send_mut(), &request_body, limits.frame_write_timeout).await?;

    let pages = read_bootstrap_governance_pages(&mut stream, &transcript, &request, limits).await?;
    stream.require_request_end(FINISH_TIMEOUT).await?;
    service
        .verify_bootstrap_pages(pending.get_mut(), pages)
        .await?;
    service.install_bootstrap(pending.get_mut())?;
    pending.mark_installed();
    let confirmation = service
        .prepare_bootstrap_confirmation(pending.get_mut())
        .await?;

    let confirmation_body = PairingBody::from_bootstrap_confirmation_for_envelope(
        &transcript,
        &envelope,
        &confirmation,
    )?;
    write_wire_body(
        stream.send_mut(),
        &confirmation_body,
        limits.frame_write_timeout,
    )
    .await?;
    stream.finish_response(FINISH_TIMEOUT).await?;
    pending.acknowledge();
    Ok(())
}

async fn read_bootstrap_governance_pages(
    stream: &mut crate::HubBiStream,
    transcript: &PairingPreAuthorizationTranscript,
    request: &AccountGovernanceRequest,
    limits: ProtocolLimits,
) -> Result<Vec<AccountGovernancePage>, PairingServiceError> {
    let mut pages = Vec::new();
    let mut envelope_count = 0usize;
    let mut body_bytes = 0usize;
    loop {
        if pages.len() == MAX_BOOTSTRAP_GOVERNANCE_PAGES {
            return Err(PairingServiceError::GovernancePagesExceeded);
        }
        let body = read_pairing_body(stream, limits).await?;
        body_bytes = checked_governance_body_bytes(body_bytes, body.payload.len())
            .ok_or(PairingServiceError::GovernanceBytesExceeded)?;
        let page = body.decode_account_governance_page_for_request(transcript, request)?;
        envelope_count = envelope_count
            .checked_add(page.unsigned.envelopes.len())
            .ok_or(PairingServiceError::GovernanceEnvelopesExceeded)?;
        if envelope_count > MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS {
            return Err(PairingServiceError::GovernanceEnvelopesExceeded);
        }
        let complete = page.unsigned.complete;
        pages.push(page);
        if complete {
            break;
        }
    }
    if pages.is_empty() {
        return Err(PairingServiceError::IncompleteGovernancePages);
    }
    assemble_account_governance_pages(request, &pages)
        .map_err(|_| PairingServiceError::IncompleteGovernancePages)?;
    Ok(pages)
}

async fn handle_authorization_reconnect<S: PairingService>(
    peer: AuthenticatedTransportPeer,
    mut stream: crate::HubBiStream,
    request_body: PairingBody,
    service: &S,
    limits: ProtocolLimits,
) -> Result<(), PairingServiceError> {
    let request = request_body.decode_authorization_request()?;
    stream.require_request_end(FINISH_TIMEOUT).await?;
    let proposal = service
        .authorization_proposal(peer, request.clone())
        .await?;
    let response = PairingBody::from_authorization_proposal_for_request(&request, &proposal)?;
    write_wire_body(stream.send_mut(), &response, limits.frame_write_timeout).await?;
    stream.finish_response(FINISH_TIMEOUT).await?;
    Ok(())
}

async fn write_pairing_response(
    stream: &mut crate::HubBiStream,
    transcript: &PairingPreAuthorizationTranscript,
    confirmation: &PairingConfirmation,
    limits: ProtocolLimits,
) -> Result<(), PairingServiceError> {
    if confirmation.role != PairingConfirmationRole::INITIATOR {
        return Err(PairingServiceError::UnexpectedConfirmationRole);
    }
    let response = PairingBody::from_confirmation(transcript, confirmation)?;
    write_wire_body(stream.send_mut(), &response, limits.frame_write_timeout).await?;
    Ok(())
}

struct PendingFinalize<'a, S: PairingService> {
    service: &'a S,
    pending: Option<S::Pending>,
}

impl<'a, S: PairingService> PendingFinalize<'a, S> {
    fn new(service: &'a S, pending: S::Pending) -> Self {
        Self {
            service,
            pending: Some(pending),
        }
    }

    fn acknowledge(&mut self) -> Result<(), PairingServiceError> {
        let pending = self
            .pending
            .take()
            .expect("pairing pending finalization is consumed once");
        self.service
            .finalize(pending, PairingResponseDelivery::Acknowledged)
    }
}

impl<S: PairingService> Drop for PendingFinalize<'_, S> {
    fn drop(&mut self) {
        if let Some(pending) = self.pending.take() {
            let _ = self
                .service
                .finalize(pending, PairingResponseDelivery::Failed);
        }
    }
}

struct PendingBootstrap<'a, S: PairingBootstrapService> {
    service: &'a S,
    pending: Option<S::BootstrapPending>,
    installed: bool,
}

impl<'a, S: PairingBootstrapService> PendingBootstrap<'a, S> {
    fn new(service: &'a S, pending: S::BootstrapPending) -> Self {
        Self {
            service,
            pending: Some(pending),
            installed: false,
        }
    }

    fn get_mut(&mut self) -> &mut S::BootstrapPending {
        self.pending
            .as_mut()
            .expect("pairing bootstrap pending state exists until completion")
    }

    fn mark_installed(&mut self) {
        self.installed = true;
    }

    fn acknowledge(&mut self) {
        let pending = self
            .pending
            .take()
            .expect("pairing bootstrap pending state is consumed once");
        self.service
            .finalize_bootstrap(pending, PairingBootstrapDelivery::Acknowledged);
    }
}

impl<S: PairingBootstrapService> Drop for PendingBootstrap<'_, S> {
    fn drop(&mut self) {
        if let Some(pending) = self.pending.take() {
            let delivery = failed_bootstrap_delivery(self.installed);
            self.service.finalize_bootstrap(pending, delivery);
        }
    }
}

pub(super) async fn read_pairing_body(
    stream: &mut crate::HubBiStream,
    limits: ProtocolLimits,
) -> Result<PairingBody, FrameIoError> {
    read_frame(
        stream.recv_mut(),
        &[MessageType::Pairing],
        limits.frame_read_timeout,
    )
    .await?
    .decode::<PairingBody>()
}

#[derive(Clone, Debug)]
pub struct PairingClient {
    dialer: HubDialer,
}

impl PairingClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::Pairing),
        }
    }

    pub async fn confirm(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        transcript: &PairingPreAuthorizationTranscript,
        session_secret: &PairingSessionSecret,
        approver_encryption_key: &DeviceEncryptionKey,
        entropy: &mut impl EntropySource,
    ) -> Result<(), PairingClientError> {
        transcript.validate_shape()?;
        let expected_initiator = iroh_endpoint_id(transcript.offer.initiator_endpoint_id)
            .map_err(|_| PairingClientError::EndpointMismatch)?;
        let expected_approver = iroh_endpoint_id(transcript.challenge.approver_endpoint_id)
            .map_err(|_| PairingClientError::EndpointMismatch)?;
        if destination.id != expected_initiator || endpoint.id() != expected_approver {
            return Err(PairingClientError::EndpointMismatch);
        }

        let connection = self.dialer.connect(endpoint, destination).await?;
        if connection.remote_id() != expected_initiator {
            connection.close(1u8.into(), b"pairing endpoint mismatch");
            return Err(PairingClientError::EndpointMismatch);
        }
        let result = match tokio::time::timeout(
            self.dialer.limits().connection_timeout,
            exchange_pairing(
                &connection,
                transcript,
                session_secret,
                approver_encryption_key,
                entropy,
                self.dialer.limits(),
            ),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(PairingClientError::Timeout),
        };
        connection.close(0u8.into(), b"pairing confirmation complete");
        result
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn bootstrap<P: PairingGovernanceProvider>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        transcript: &PairingPreAuthorizationTranscript,
        session_secret: &PairingSessionSecret,
        bundle: &PairingBootstrapBundle,
        approver_encryption_key: &DeviceEncryptionKey,
        entropy: &mut impl EntropySource,
        provider: &P,
    ) -> Result<(), PairingClientError> {
        transcript.validate_shape()?;
        bundle
            .validate_for_transcript(transcript)
            .map_err(|_| PairingClientError::BootstrapBundleMismatch)?;
        let expected_initiator = iroh_endpoint_id(transcript.offer.initiator_endpoint_id)
            .map_err(|_| PairingClientError::EndpointMismatch)?;
        let expected_approver = iroh_endpoint_id(transcript.challenge.approver_endpoint_id)
            .map_err(|_| PairingClientError::EndpointMismatch)?;
        if destination.id != expected_initiator || endpoint.id() != expected_approver {
            return Err(PairingClientError::EndpointMismatch);
        }

        let connection = self.dialer.connect(endpoint, destination).await?;
        if connection.remote_id() != expected_initiator {
            connection.close(1u8.into(), b"pairing endpoint mismatch");
            return Err(PairingClientError::EndpointMismatch);
        }
        let result = match tokio::time::timeout(
            self.dialer.limits().connection_timeout,
            exchange_bootstrap(
                &connection,
                transcript,
                session_secret,
                bundle,
                approver_encryption_key,
                entropy,
                provider,
                self.dialer.limits(),
            ),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(PairingClientError::Timeout),
        };
        connection.close(0u8.into(), b"pairing bootstrap complete");
        result
    }

    pub async fn request_authorization_proposal(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<VerifiedPairingAuthorizationProposal, PairingClientError> {
        transcript.validate_shape()?;
        let expected_initiator = iroh_endpoint_id(transcript.offer.initiator_endpoint_id)
            .map_err(|_| PairingClientError::EndpointMismatch)?;
        let expected_approver = iroh_endpoint_id(transcript.challenge.approver_endpoint_id)
            .map_err(|_| PairingClientError::EndpointMismatch)?;
        if destination.id != expected_initiator || endpoint.id() != expected_approver {
            return Err(PairingClientError::EndpointMismatch);
        }

        let connection = self.dialer.connect(endpoint, destination).await?;
        if connection.remote_id() != expected_initiator {
            connection.close(1u8.into(), b"pairing endpoint mismatch");
            return Err(PairingClientError::EndpointMismatch);
        }
        let result = match tokio::time::timeout(
            self.dialer.limits().connection_timeout,
            exchange_authorization_proposal(&connection, transcript, self.dialer.limits()),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(PairingClientError::Timeout),
        };
        connection.close(0u8.into(), b"pairing authorization proposal complete");
        result
    }
}

impl Default for PairingClient {
    fn default() -> Self {
        Self::new()
    }
}

async fn exchange_pairing(
    connection: &HubConnection,
    transcript: &PairingPreAuthorizationTranscript,
    session_secret: &PairingSessionSecret,
    approver_encryption_key: &DeviceEncryptionKey,
    entropy: &mut impl EntropySource,
    limits: ProtocolLimits,
) -> Result<(), PairingClientError> {
    let exporter_secret = export_pairing_secret(connection, transcript)?;
    let approver_confirmation = seal_pairing_confirmation(
        session_secret,
        &exporter_secret,
        transcript,
        PairingConfirmationRole::APPROVER,
        entropy,
    )?;
    let transcript_body = PairingBody::from_pre_authorization(transcript)?;
    let confirmation_body = PairingBody::from_confirmation(transcript, &approver_confirmation)?;

    let mut stream = connection.open_bi().await?;
    write_wire_body(
        stream.send_mut(),
        &transcript_body,
        limits.frame_write_timeout,
    )
    .await?;
    write_wire_body(
        stream.send_mut(),
        &confirmation_body,
        limits.frame_write_timeout,
    )
    .await?;

    let initiator_confirmation = read_pairing_body(&mut stream, limits)
        .await?
        .decode_confirmation_for(transcript)?;
    if initiator_confirmation.role != PairingConfirmationRole::INITIATOR {
        return Err(PairingClientError::UnexpectedConfirmationRole);
    }
    open_pairing_confirmation(
        approver_encryption_key,
        session_secret,
        &exporter_secret,
        transcript,
        PairingConfirmationRole::INITIATOR,
        &initiator_confirmation,
    )?;
    let completion = PairingBody::from_completion(transcript, &initiator_confirmation)?;
    write_wire_body(stream.send_mut(), &completion, limits.frame_write_timeout).await?;
    stream.finish_request()?;
    stream.require_response_end(FINISH_TIMEOUT).await?;
    Ok(())
}

async fn exchange_authorization_proposal(
    connection: &HubConnection,
    transcript: &PairingPreAuthorizationTranscript,
    limits: ProtocolLimits,
) -> Result<VerifiedPairingAuthorizationProposal, PairingClientError> {
    let request = PairingAuthorizationRequest::for_transcript(transcript)
        .map_err(|_| PairingClientError::AuthorizationProposalMismatch)?;
    let request_body = PairingBody::from_authorization_request(transcript)?;
    let mut stream = connection.open_bi().await?;
    write_wire_body(stream.send_mut(), &request_body, limits.frame_write_timeout).await?;
    stream.finish_request()?;

    let proposal = read_pairing_body(&mut stream, limits)
        .await?
        .decode_authorization_proposal_for(transcript)?;
    if proposal.session_id != request.session_id
        || proposal.transcript_digest != request.transcript_digest
    {
        return Err(PairingClientError::AuthorizationProposalMismatch);
    }
    let verified = verify_pairing_authorization_proposal(&proposal, transcript)?;
    stream.require_response_end(FINISH_TIMEOUT).await?;
    Ok(verified)
}

#[allow(clippy::too_many_arguments)]
async fn exchange_bootstrap<P: PairingGovernanceProvider>(
    connection: &HubConnection,
    transcript: &PairingPreAuthorizationTranscript,
    session_secret: &PairingSessionSecret,
    bundle: &PairingBootstrapBundle,
    approver_encryption_key: &DeviceEncryptionKey,
    entropy: &mut impl EntropySource,
    provider: &P,
    limits: ProtocolLimits,
) -> Result<(), PairingClientError> {
    let exporter_secret = export_pairing_secret(connection, transcript)?;
    let envelope = seal_pairing_bootstrap(
        session_secret,
        &exporter_secret,
        transcript,
        bundle,
        entropy,
    )?;
    let envelope_body = PairingBody::from_bootstrap_envelope(transcript, &envelope)?;
    let mut stream = connection.open_bi().await?;
    write_wire_body(
        stream.send_mut(),
        &envelope_body,
        limits.frame_write_timeout,
    )
    .await?;

    let request = read_pairing_body(&mut stream, limits)
        .await?
        .decode_account_governance_request_for_bootstrap(transcript, &envelope, bundle)?;
    let target = bundle
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == transcript.offer.initiator_device_id
                && entry.device_generation == transcript.offer.proposed_device_generation
                && entry.transport_binding.unsigned.iroh_endpoint_id
                    == transcript.offer.initiator_endpoint_id
        })
        .ok_or(PairingClientError::BootstrapBundleMismatch)?;
    verify_account_governance_request_signature(target.signing_public_key, &request)?;

    let pages = provider
        .governance_pages(&request)
        .await
        .ok_or(PairingClientError::GovernanceProviderRejected)?;
    validate_bootstrap_governance_pages(&request, &pages)?;
    for page in &pages {
        let body =
            PairingBody::from_account_governance_page_for_request(transcript, &request, page)?;
        write_wire_body(stream.send_mut(), &body, limits.frame_write_timeout).await?;
    }
    stream.finish_request()?;

    let confirmation = read_pairing_body(&mut stream, limits)
        .await?
        .decode_bootstrap_confirmation_for_envelope(transcript, &envelope)?;
    open_pairing_bootstrap_confirmation(
        approver_encryption_key,
        session_secret,
        &exporter_secret,
        transcript,
        &envelope,
        &confirmation,
    )?;
    stream.require_response_end(FINISH_TIMEOUT).await?;
    Ok(())
}

fn validate_bootstrap_governance_pages(
    request: &AccountGovernanceRequest,
    pages: &[AccountGovernancePage],
) -> Result<(), PairingClientError> {
    if pages.is_empty() {
        return Err(PairingClientError::IncompleteGovernancePages);
    }
    if pages.len() > MAX_BOOTSTRAP_GOVERNANCE_PAGES {
        return Err(PairingClientError::GovernancePagesExceeded);
    }
    let envelope_count = pages.iter().try_fold(0usize, |count, page| {
        count.checked_add(page.unsigned.envelopes.len())
    });
    if envelope_count.is_none_or(|count| count > MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS) {
        return Err(PairingClientError::GovernanceEnvelopesExceeded);
    }
    let body_bytes = pages.iter().try_fold(0usize, |count, page| {
        encode_canonical_body(page)
            .ok()
            .and_then(|body| checked_governance_body_bytes(count, body.len()))
    });
    if body_bytes.is_none() {
        return Err(PairingClientError::GovernanceBytesExceeded);
    }
    assemble_account_governance_pages(request, pages)
        .map_err(|_| PairingClientError::IncompleteGovernancePages)?;
    Ok(())
}

fn checked_governance_body_bytes(current: usize, next: usize) -> Option<usize> {
    current
        .checked_add(next)
        .filter(|total| *total <= MAX_ACCOUNT_GOVERNANCE_EVIDENCE_BODY_BYTES)
}

fn failed_bootstrap_delivery(installed: bool) -> PairingBootstrapDelivery {
    if installed {
        PairingBootstrapDelivery::FailedAfterInstall
    } else {
        PairingBootstrapDelivery::FailedBeforeInstall
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PairingBootstrapDelivery, checked_governance_body_bytes, failed_bootstrap_delivery,
    };
    use hub_core::account_governance::MAX_ACCOUNT_GOVERNANCE_EVIDENCE_BODY_BYTES;

    #[test]
    fn governance_stream_byte_budget_is_exact() {
        assert_eq!(
            checked_governance_body_bytes(MAX_ACCOUNT_GOVERNANCE_EVIDENCE_BODY_BYTES - 1, 1,),
            Some(MAX_ACCOUNT_GOVERNANCE_EVIDENCE_BODY_BYTES)
        );
        assert_eq!(
            checked_governance_body_bytes(MAX_ACCOUNT_GOVERNANCE_EVIDENCE_BODY_BYTES, 1),
            None
        );
        assert_eq!(checked_governance_body_bytes(usize::MAX, 1), None);
    }

    #[test]
    fn bootstrap_failure_distinguishes_durable_install() {
        assert_eq!(
            failed_bootstrap_delivery(false),
            PairingBootstrapDelivery::FailedBeforeInstall
        );
        assert_eq!(
            failed_bootstrap_delivery(true),
            PairingBootstrapDelivery::FailedAfterInstall
        );
    }
}

fn export_pairing_secret(
    connection: &HubConnection,
    transcript: &PairingPreAuthorizationTranscript,
) -> Result<PairingExporterSecret, PairingExporterError> {
    let context = pairing_exporter_context(transcript)?;
    let mut output = Zeroizing::new([0_u8; EXPORTER_BYTES]);
    connection
        .export_keying_material(&mut output[..], PAIRING_EXPORTER_LABEL, &context)
        .map_err(|_| PairingExporterError::Export)?;
    PairingExporterSecret::try_from_bytes(*output).map_err(PairingExporterError::Crypto)
}

fn iroh_endpoint_id(value: IrohEndpointId) -> Result<iroh::EndpointId, iroh::KeyParsingError> {
    iroh::EndpointId::from_bytes(value.as_bytes())
}

#[derive(Debug, thiserror::Error)]
enum PairingExporterError {
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error("Iroh pairing exporter failed")]
    Export,
}

#[derive(Debug, thiserror::Error)]
pub enum PairingServiceError {
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error(transparent)]
    Body(#[from] PairingControlError),
    #[error(transparent)]
    Shape(#[from] hub_core::pairing::PairingShapeError),
    #[error("pairing connection exporter failed")]
    Exporter,
    #[error("authenticated pairing peer does not match transcript")]
    AuthenticatedPeerMismatch,
    #[error("pairing confirmation role is invalid for message direction")]
    UnexpectedConfirmationRole,
    #[error("pairing application rejected confirmation")]
    Rejected,
    #[error("pairing governance page sequence is empty or incomplete")]
    IncompleteGovernancePages,
    #[error("pairing governance page count exceeds protocol limit")]
    GovernancePagesExceeded,
    #[error("pairing governance envelope count exceeds protocol limit")]
    GovernanceEnvelopesExceeded,
    #[error("pairing governance bytes exceed protocol limit")]
    GovernanceBytesExceeded,
    #[error("pairing exchange deadline elapsed")]
    Timeout,
}

#[derive(Debug, thiserror::Error)]
pub enum PairingClientError {
    #[error(transparent)]
    Connect(#[from] HubConnectError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error(transparent)]
    Body(#[from] PairingControlError),
    #[error(transparent)]
    Shape(#[from] hub_core::pairing::PairingShapeError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error("pairing connection exporter failed")]
    Exporter,
    #[error("pairing endpoint does not match transcript")]
    EndpointMismatch,
    #[error("pairing confirmation role is invalid for message direction")]
    UnexpectedConfirmationRole,
    #[error("pairing authorization proposal does not match request")]
    AuthorizationProposalMismatch,
    #[error("pairing bootstrap bundle does not match transcript")]
    BootstrapBundleMismatch,
    #[error("pairing governance provider rejected request")]
    GovernanceProviderRejected,
    #[error("pairing governance page sequence is empty or incomplete")]
    IncompleteGovernancePages,
    #[error("pairing governance page count exceeds protocol limit")]
    GovernancePagesExceeded,
    #[error("pairing governance envelope count exceeds protocol limit")]
    GovernanceEnvelopesExceeded,
    #[error("pairing governance bytes exceed protocol limit")]
    GovernanceBytesExceeded,
    #[error("pairing exchange deadline elapsed")]
    Timeout,
}

impl From<PairingExporterError> for PairingServiceError {
    fn from(_: PairingExporterError) -> Self {
        Self::Exporter
    }
}

impl From<PairingExporterError> for PairingClientError {
    fn from(_: PairingExporterError) -> Self {
        Self::Exporter
    }
}
