use std::{fmt, future::Future, time::Duration};

use hub_core::{
    account_governance::{
        AccountGovernancePage, AccountGovernanceRequest, AccountGovernanceRequestUnsigned,
        MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS, MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES,
        assemble_account_governance_pages,
    },
    codec::encode_canonical_body,
    control::{PairingBody, PairingControlError},
    ids::IrohEndpointId as CoreEndpointId,
    message::MessageType,
    pairing_bootstrap::{PairingBootstrapBundle, derive_pairing_bootstrap_hash},
    pairing_recovery::{
        PAIRING_RECOVERY_EXPORTER_LABEL, PairingRecoveryBootstrap, PairingRecoveryInstalled,
        PairingRecoveryRequest,
    },
    wire::{AccountGovernanceRequestNonce, Ed25519PublicKey, WireVersion},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, OpenedPairingRecoveryBootstrap,
    PairingRecoveryExporterSecret, PreparedPairingRecoveryRequest,
    create_pairing_recovery_installed, create_pairing_recovery_request,
    open_pairing_recovery_bootstrap, pairing_recovery_exporter_context,
    verify_account_governance_page_signature, verify_account_governance_request_signature,
    verify_pairing_recovery_bootstrap_signature, verify_pairing_recovery_installed,
};
use zeroize::Zeroizing;

use crate::resources::{AUTHORITY_EXCHANGE_SERVICE_ALLOWANCE, AUTHORITY_PAGE_FRAME_TIMEOUT};
use crate::{
    AuthenticatedTransportPeer, FrameIoError, HubConnectError, HubConnection, HubDialer,
    HubProtocol, HubStreamError, IrohEndpoint, IrohEndpointAddr, ProtocolLimits, read_frame,
    write_wire_body,
};

use super::pairing::{
    account_governance_exchange_timeout, can_accept_account_governance_page,
    valid_account_governance_page_count,
};

use crate::resources::STREAM_FINISH_TIMEOUT as FINISH_TIMEOUT;
const EXPORTER_BYTES: usize = 32;
// Pairing close codes 2–6 are assigned in pairing.rs. This is an advisory
// from the authenticated source. It never authorizes a local discard.
const WITHDRAWN_CLOSE_CODE: u32 = 7;

/// App boundary for authorized recovery preparation and governance serving.
pub trait PairingRecoveryService: Send + Sync + fmt::Debug + 'static {
    type Pending: Send + 'static;

    /// Verifies current account authority and prepares one fresh signed,
    /// encrypted bootstrap. No network resource is held across this callback.
    fn prepare(
        &self,
        peer: AuthenticatedTransportPeer,
        request: PairingRecoveryRequest,
        exporter: PairingRecoveryExporterSecret,
    ) -> impl Future<
        Output = Result<PreparedPairingRecovery<Self::Pending>, PairingRecoveryServiceError>,
    > + Send;

    /// Returns pages only for the exact signed request supplied by the handler.
    fn governance_pages(
        &self,
        pending: &mut Self::Pending,
        request: AccountGovernanceRequest,
    ) -> impl Future<Output = Result<Vec<AccountGovernancePage>, PairingRecoveryServiceError>> + Send;

    /// Runs only after an exact signed installed acknowledgement and request EOF.
    fn finalize(
        &self,
        pending: Self::Pending,
        installed: PairingRecoveryInstalled,
    ) -> Result<(), PairingRecoveryServiceError>;
}

pub struct PreparedPairingRecovery<P> {
    bootstrap: PairingRecoveryBootstrap,
    bundle: PairingBootstrapBundle,
    pending: P,
}

impl<P> PreparedPairingRecovery<P> {
    #[must_use]
    pub fn new(
        bootstrap: PairingRecoveryBootstrap,
        bundle: PairingBootstrapBundle,
        pending: P,
    ) -> Self {
        Self {
            bootstrap,
            bundle,
            pending,
        }
    }

    fn into_parts(self) -> (PairingRecoveryBootstrap, PairingBootstrapBundle, P) {
        (self.bootstrap, self.bundle, self.pending)
    }
}

impl<P> fmt::Debug for PreparedPairingRecovery<P> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreparedPairingRecovery")
            .field("bootstrap", &"[REDACTED]")
            .field("bundle", &"[REDACTED]")
            .field("pending", &"[REDACTED]")
            .finish()
    }
}

pub(super) async fn handle_recovery_from_first<S: PairingRecoveryService>(
    connection: &HubConnection,
    local_endpoint_id: CoreEndpointId,
    peer: AuthenticatedTransportPeer,
    mut stream: crate::HubBiStream,
    first: PairingBody,
    service: &S,
    limits: ProtocolLimits,
) -> Result<(), PairingRecoveryProtocolError> {
    let request = first.decode_recovery_request()?;

    // Cheap authenticated transport bindings precede exporter and app work.
    if peer.endpoint_id() != request.unsigned.requester_endpoint_id
        || request.unsigned.source_endpoint_id != local_endpoint_id
    {
        return Err(PairingRecoveryProtocolError::Unavailable);
    }

    let exporter = export_recovery_secret_for_request(connection, &request)?;
    let prepared = match service.prepare(peer, request.clone(), exporter).await {
        Ok(prepared) => prepared,
        Err(PairingRecoveryServiceError::Withdrawn) => {
            connection.close(WITHDRAWN_CLOSE_CODE.into(), b"pairing approval withdrawn");
            return Ok(());
        }
        Err(PairingRecoveryServiceError::Unavailable) => {
            return Err(PairingRecoveryProtocolError::Unavailable);
        }
    };
    let (bootstrap, bundle, mut pending) = prepared.into_parts();
    validate_prepared_recovery(&request, &bootstrap, &bundle)?;

    let bootstrap_body = PairingBody::from_recovery_bootstrap(&request, &bootstrap)?;
    write_wire_body(
        stream.send_mut(),
        &bootstrap_body,
        limits.frame_write_timeout,
    )
    .await?;

    let governance_request = read_pairing_body(&mut stream, limits.frame_read_timeout)
        .await?
        .decode_account_governance_request_for_recovery(&request, &bootstrap, &bundle)?;
    verify_account_governance_request_signature(
        request.unsigned.authorization_proposal.signing_public_key,
        &governance_request,
    )
    .map_err(|_| PairingRecoveryProtocolError::Unavailable)?;

    let pages = service
        .governance_pages(&mut pending, governance_request.clone())
        .await
        .map_err(|_| PairingRecoveryProtocolError::Unavailable)?;
    let source_signing_key = source_signing_key(&request, &bundle)?;
    validate_governance_pages(&governance_request, &pages, source_signing_key)?;
    for page in &pages {
        let body = PairingBody::from_account_governance_page_for_request(
            &request.unsigned.transcript,
            &governance_request,
            page,
        )?;
        write_wire_body(stream.send_mut(), &body, AUTHORITY_PAGE_FRAME_TIMEOUT).await?;
    }

    // The requester validates and durably installs the full authority closure before its ACK.
    let installed = read_pairing_body(&mut stream, account_governance_exchange_timeout())
        .await?
        .decode_recovery_installed_for(&request, &bootstrap)?;
    stream.require_request_end(FINISH_TIMEOUT).await?;
    verify_pairing_recovery_installed(&request, &bootstrap, &installed)
        .map_err(|_| PairingRecoveryProtocolError::Unavailable)?;
    service
        .finalize(pending, installed)
        .map_err(|_| PairingRecoveryProtocolError::Unavailable)?;
    stream
        .finish_response(crate::resources::finish_timeout(connection))
        .await?;
    Ok(())
}

fn validate_prepared_recovery(
    request: &PairingRecoveryRequest,
    bootstrap: &PairingRecoveryBootstrap,
    bundle: &PairingBootstrapBundle,
) -> Result<(), PairingRecoveryProtocolError> {
    bootstrap
        .validate_for_request(request)
        .map_err(|_| PairingRecoveryProtocolError::Unavailable)?;
    bundle
        .validate_for_recovery(
            &request.unsigned.transcript,
            &request.unsigned.authorization_proposal,
            request.unsigned.source,
            request.unsigned.source_endpoint_id,
        )
        .map_err(|_| PairingRecoveryProtocolError::Unavailable)?;
    let metadata = &bootstrap.unsigned.metadata;
    let bootstrap_hash = derive_pairing_bootstrap_hash(bundle)
        .map_err(|_| PairingRecoveryProtocolError::Unavailable)?;
    if metadata.authorization_operation_id != bundle.authorization_operation_id
        || metadata.bootstrap_hash != bootstrap_hash
    {
        return Err(PairingRecoveryProtocolError::Unavailable);
    }
    let key = source_signing_key(request, bundle)?;
    verify_pairing_recovery_bootstrap_signature(key, bootstrap)
        .map_err(|_| PairingRecoveryProtocolError::Unavailable)
}

fn source_signing_key(
    request: &PairingRecoveryRequest,
    bundle: &PairingBootstrapBundle,
) -> Result<Ed25519PublicKey, PairingRecoveryProtocolError> {
    bundle
        .manifest
        .decode()
        .map_err(|_| PairingRecoveryProtocolError::Unavailable)?
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == request.unsigned.source.device_id
                && entry.device_generation == request.unsigned.source.device_generation
                && entry.iroh_endpoint_id == request.unsigned.source_endpoint_id
        })
        .map(|entry| entry.signing_public_key)
        .ok_or(PairingRecoveryProtocolError::Unavailable)
}

#[derive(Clone, Debug)]
pub struct PairingRecoveryClient {
    dialer: HubDialer,
}

impl PairingRecoveryClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dialer: HubDialer::new(HubProtocol::Pairing),
        }
    }

    pub async fn begin(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        requester: &DeviceKeyBundle,
        prepared: PreparedPairingRecoveryRequest,
        expected_source_signing_key: Ed25519PublicKey,
        entropy: &mut impl EntropySource,
    ) -> Result<PairingRecoveryInstallSession, PairingRecoveryClientError> {
        let expected_requester = iroh_endpoint_id(prepared.requester_endpoint_id())?;
        let expected_source = iroh_endpoint_id(prepared.source_endpoint_id())?;
        if endpoint.id() != expected_requester || destination.id != expected_source {
            return Err(PairingRecoveryClientError::EndpointMismatch);
        }
        let exporter_context = prepared.exporter_context();
        let connection = self.dialer.connect(endpoint, destination).await?;
        if connection.remote_id() != expected_source {
            connection.close(1u8.into(), b"pairing recovery endpoint mismatch");
            return Err(PairingRecoveryClientError::EndpointMismatch);
        }
        let result = tokio::time::timeout(
            account_governance_exchange_timeout(),
            begin_exchange(
                &connection,
                endpoint.id(),
                requester,
                prepared,
                exporter_context,
                expected_source_signing_key,
                entropy,
                self.dialer.limits(),
            ),
        )
        .await;
        match result {
            Ok(Ok(exchange)) => Ok(PairingRecoveryInstallSession {
                connection: Some(connection),
                stream: Some(exchange.stream),
                request: exchange.request,
                bootstrap: exchange.bootstrap,
                opened: exchange.opened,
                governance_request: exchange.governance_request,
                governance_pages: exchange.governance_pages,
                limits: self.dialer.limits(),
            }),
            Ok(Err(error)) => {
                connection.close(1u8.into(), b"pairing recovery failed");
                Err(error)
            }
            Err(_) => {
                connection.close(1u8.into(), b"pairing recovery timeout");
                Err(PairingRecoveryClientError::Timeout)
            }
        }
    }
}

impl Default for PairingRecoveryClient {
    fn default() -> Self {
        Self::new()
    }
}

struct BeginExchange {
    stream: crate::HubBiStream,
    request: PairingRecoveryRequest,
    bootstrap: PairingRecoveryBootstrap,
    opened: OpenedPairingRecoveryBootstrap,
    governance_request: AccountGovernanceRequest,
    governance_pages: Vec<AccountGovernancePage>,
}

#[allow(clippy::too_many_arguments)]
async fn begin_exchange(
    connection: &HubConnection,
    local_endpoint_id: iroh::EndpointId,
    requester: &DeviceKeyBundle,
    prepared: PreparedPairingRecoveryRequest,
    exporter_context: [u8; 32],
    expected_source_signing_key: Ed25519PublicKey,
    entropy: &mut impl EntropySource,
    limits: ProtocolLimits,
) -> Result<BeginExchange, PairingRecoveryClientError> {
    let exporter = export_recovery_secret(connection, &exporter_context)?;
    let request = create_pairing_recovery_request(requester, prepared, &exporter)?;
    if CoreEndpointId::from_bytes(*local_endpoint_id.as_bytes())
        != request.unsigned.requester_endpoint_id
        || CoreEndpointId::from_bytes(*connection.remote_id().as_bytes())
            != request.unsigned.source_endpoint_id
    {
        return Err(PairingRecoveryClientError::EndpointMismatch);
    }

    let mut stream = connection.open_bi().await?;
    let request_body = PairingBody::from_recovery_request(&request)?;
    write_wire_body(stream.send_mut(), &request_body, limits.frame_write_timeout).await?;

    // The authorized source prepares current authority before returning the small bootstrap.
    // Its service allowance precedes the ordinary frame transport allowance.
    let bootstrap = read_pairing_body(
        &mut stream,
        AUTHORITY_EXCHANGE_SERVICE_ALLOWANCE.saturating_add(limits.frame_read_timeout),
    )
    .await
    .map_err(|error| {
        use iroh::endpoint::{ConnectionError, ReadError, ReadExactError};
        match &error {
            FrameIoError::ReadHeader(ReadExactError::ReadError(ReadError::ConnectionLost(
                ConnectionError::ApplicationClosed(close),
            ))) if close.error_code.into_inner() == u64::from(WITHDRAWN_CLOSE_CODE) => {
                PairingRecoveryClientError::Withdrawn
            }
            _ => PairingRecoveryClientError::Frame(error),
        }
    })?
    .decode_recovery_bootstrap_for(&request)?;
    let opened = open_pairing_recovery_bootstrap(
        requester.encryption_key(),
        &request,
        expected_source_signing_key,
        &exporter,
        &bootstrap,
    )?;
    let governance_request = recovery_governance_request(requester, &request, &opened, entropy)?;
    let governance_body = PairingBody::from_account_governance_request_for_recovery(
        &request,
        &bootstrap,
        opened.bundle(),
        &governance_request,
    )?;
    write_wire_body(
        stream.send_mut(),
        &governance_body,
        limits.frame_write_timeout,
    )
    .await?;

    let governance_pages = read_governance_pages(
        &mut stream,
        &request,
        &governance_request,
        expected_source_signing_key,
    )
    .await?;
    Ok(BeginExchange {
        stream,
        request,
        bootstrap,
        opened,
        governance_request,
        governance_pages,
    })
}

fn recovery_governance_request(
    requester: &DeviceKeyBundle,
    recovery_request: &PairingRecoveryRequest,
    opened: &OpenedPairingRecoveryBootstrap,
    entropy: &mut impl EntropySource,
) -> Result<AccountGovernanceRequest, PairingRecoveryClientError> {
    let bundle = opened.bundle();
    let manifest = bundle
        .manifest
        .decode()
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let mut nonce = [0_u8; 32];
    entropy.fill(&mut nonce)?;
    requester
        .sign_account_governance_request(AccountGovernanceRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: manifest.id_body.account_id,
            target_manifest_id: manifest.manifest_id,
            target_heads: bundle.catch_up.governance_heads.clone(),
            bootstrap_hash: opened.metadata().bootstrap_hash,
            requester_device_id: recovery_request.unsigned.requester.device_id,
            requester_device_generation: recovery_request.unsigned.requester.device_generation,
            requester_manifest_id: manifest.manifest_id,
            initiator_endpoint_id: recovery_request.unsigned.requester_endpoint_id,
            responder_endpoint_id: recovery_request.unsigned.source_endpoint_id,
            request_nonce: AccountGovernanceRequestNonce::from_bytes(nonce),
            limit: bundle.catch_up.governance_page_records,
        })
        .map_err(PairingRecoveryClientError::Crypto)
}

async fn read_governance_pages(
    stream: &mut crate::HubBiStream,
    recovery_request: &PairingRecoveryRequest,
    request: &AccountGovernanceRequest,
    source_signing_key: Ed25519PublicKey,
) -> Result<Vec<AccountGovernancePage>, PairingRecoveryClientError> {
    let mut pages = Vec::new();
    let mut envelope_count = 0usize;
    let mut body_bytes = 0usize;
    loop {
        if !can_accept_account_governance_page(pages.len()) {
            return Err(PairingRecoveryClientError::Unavailable);
        }
        let body = read_pairing_page_body(stream).await?;
        body_bytes = checked_governance_body_bytes(body_bytes, body.payload.len())
            .ok_or(PairingRecoveryClientError::Unavailable)?;
        let page = body.decode_account_governance_page_for_request(
            &recovery_request.unsigned.transcript,
            request,
        )?;
        verify_account_governance_page_signature(source_signing_key, &page)
            .map_err(|_| PairingRecoveryClientError::Unavailable)?;
        envelope_count = envelope_count
            .checked_add(page.unsigned.envelopes.len())
            .ok_or(PairingRecoveryClientError::Unavailable)?;
        if envelope_count > MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS {
            return Err(PairingRecoveryClientError::Unavailable);
        }
        let complete = page.unsigned.complete;
        pages.push(page);
        if complete {
            break;
        }
    }
    assemble_account_governance_pages(request, &pages)
        .map_err(|_| PairingRecoveryClientError::Unavailable)?;
    Ok(pages)
}

fn validate_governance_pages(
    request: &AccountGovernanceRequest,
    pages: &[AccountGovernancePage],
    source_signing_key: Ed25519PublicKey,
) -> Result<(), PairingRecoveryProtocolError> {
    if !valid_account_governance_page_count(pages.len()) {
        return Err(PairingRecoveryProtocolError::Unavailable);
    }
    let mut envelopes = 0usize;
    let mut bytes = 0usize;
    for page in pages {
        envelopes = envelopes
            .checked_add(page.unsigned.envelopes.len())
            .ok_or(PairingRecoveryProtocolError::Unavailable)?;
        bytes = checked_governance_body_bytes(
            bytes,
            encode_canonical_body(page)
                .map_err(|_| PairingRecoveryProtocolError::Unavailable)?
                .len(),
        )
        .ok_or(PairingRecoveryProtocolError::Unavailable)?;
        verify_account_governance_page_signature(source_signing_key, page)
            .map_err(|_| PairingRecoveryProtocolError::Unavailable)?;
    }
    if envelopes > MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS {
        return Err(PairingRecoveryProtocolError::Unavailable);
    }
    assemble_account_governance_pages(request, pages)
        .map_err(|_| PairingRecoveryProtocolError::Unavailable)?;
    Ok(())
}

fn checked_governance_body_bytes(current: usize, next: usize) -> Option<usize> {
    current
        .checked_add(next)
        .filter(|total| *total <= MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES)
}

fn iroh_endpoint_id(value: CoreEndpointId) -> Result<iroh::EndpointId, PairingRecoveryClientError> {
    iroh::EndpointId::from_bytes(value.as_bytes())
        .map_err(|_| PairingRecoveryClientError::EndpointMismatch)
}

async fn read_pairing_body(
    stream: &mut crate::HubBiStream,
    timeout: Duration,
) -> Result<PairingBody, FrameIoError> {
    read_frame(stream.recv_mut(), &[MessageType::Pairing], timeout)
        .await?
        .decode()
}

async fn read_pairing_page_body(
    stream: &mut crate::HubBiStream,
) -> Result<PairingBody, FrameIoError> {
    read_frame(
        stream.recv_mut(),
        &[MessageType::Pairing],
        AUTHORITY_PAGE_FRAME_TIMEOUT,
    )
    .await?
    .decode()
}

fn export_recovery_secret_for_request(
    connection: &HubConnection,
    request: &PairingRecoveryRequest,
) -> Result<PairingRecoveryExporterSecret, PairingRecoveryProtocolError> {
    let context = pairing_recovery_exporter_context(request)
        .map_err(|_| PairingRecoveryProtocolError::Unavailable)?;
    export_recovery_secret(connection, &context)
        .map_err(|_| PairingRecoveryProtocolError::Unavailable)
}

fn export_recovery_secret(
    connection: &HubConnection,
    context: &[u8; 32],
) -> Result<PairingRecoveryExporterSecret, PairingRecoveryClientError> {
    let mut output = Zeroizing::new([0_u8; EXPORTER_BYTES]);
    connection
        .export_keying_material(&mut output[..], PAIRING_RECOVERY_EXPORTER_LABEL, context)
        .map_err(|_| PairingRecoveryClientError::Exporter)?;
    PairingRecoveryExporterSecret::try_from_bytes(*output)
        .map_err(PairingRecoveryClientError::Crypto)
}

pub struct PairingRecoveryInstallSession {
    connection: Option<HubConnection>,
    stream: Option<crate::HubBiStream>,
    request: PairingRecoveryRequest,
    bootstrap: PairingRecoveryBootstrap,
    opened: OpenedPairingRecoveryBootstrap,
    governance_request: AccountGovernanceRequest,
    governance_pages: Vec<AccountGovernancePage>,
    limits: ProtocolLimits,
}

impl PairingRecoveryInstallSession {
    #[must_use]
    pub fn request(&self) -> &PairingRecoveryRequest {
        &self.request
    }

    #[must_use]
    pub fn bootstrap(&self) -> &PairingRecoveryBootstrap {
        &self.bootstrap
    }

    #[must_use]
    pub fn opened(&self) -> &OpenedPairingRecoveryBootstrap {
        &self.opened
    }

    #[must_use]
    pub fn governance_request(&self) -> &AccountGovernanceRequest {
        &self.governance_request
    }

    #[must_use]
    pub fn governance_pages(&self) -> &[AccountGovernancePage] {
        &self.governance_pages
    }

    /// Sends no acknowledgement until the caller has durably installed the
    /// exact opened bootstrap and governance closure.
    pub async fn acknowledge(
        mut self,
        requester: &DeviceKeyBundle,
        activation: &hub_core::governance::GovernanceEnvelope,
    ) -> Result<PairingRecoveryInstalled, PairingRecoveryClientError> {
        let installed =
            create_pairing_recovery_installed(requester, &self.request, &self.opened, activation)?;
        let body =
            PairingBody::from_recovery_installed(&self.request, &self.bootstrap, &installed)?;
        let mut stream = self
            .stream
            .take()
            .expect("recovery install session owns one stream");
        let exchange = async {
            write_wire_body(stream.send_mut(), &body, self.limits.frame_write_timeout).await?;
            stream.finish_request()?;
            // The source finishes only after it verified this acknowledgement and durably
            // finalized the recovery: as long as that may take, not a bare close's bound.
            stream
                .require_response_end(account_governance_exchange_timeout())
                .await?;
            Ok::<(), PairingRecoveryClientError>(())
        };
        tokio::time::timeout(self.limits.connection_timeout, exchange)
            .await
            .map_err(|_| PairingRecoveryClientError::Timeout)??;
        if let Some(connection) = self.connection.take() {
            // The source closes first once it saw its response acknowledged (see pairing's
            // `close_pairing_result`).
            let _ = tokio::time::timeout(
                crate::resources::finish_timeout(&connection),
                connection.closed(),
            )
            .await;
            connection.close(0u8.into(), b"pairing recovery installed");
        }
        Ok(installed)
    }
}

impl fmt::Debug for PairingRecoveryInstallSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingRecoveryInstallSession")
            .field("request", &self.request)
            .field("bootstrap", &"[REDACTED]")
            .field("opened", &"[REDACTED]")
            .field("governance_request", &self.governance_request)
            .field("governance_pages", &self.governance_pages.len())
            .finish_non_exhaustive()
    }
}

impl Drop for PairingRecoveryInstallSession {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
            connection.close(1u8.into(), b"pairing recovery not acknowledged");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PairingRecoveryServiceError {
    #[error("pairing approval withdrawn")]
    Withdrawn,
    #[error("pairing recovery unavailable")]
    Unavailable,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum PairingRecoveryProtocolError {
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error(transparent)]
    Body(#[from] PairingControlError),
    #[error("pairing recovery unavailable")]
    Unavailable,
}

#[derive(Debug, thiserror::Error)]
pub enum PairingRecoveryClientError {
    #[error("pairing approval withdrawn")]
    Withdrawn,
    #[error(transparent)]
    Connect(#[from] HubConnectError),
    #[error(transparent)]
    Stream(#[from] HubStreamError),
    #[error(transparent)]
    Frame(#[from] FrameIoError),
    #[error(transparent)]
    Body(#[from] PairingControlError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error("pairing recovery endpoint mismatch")]
    EndpointMismatch,
    #[error("pairing recovery exporter failed")]
    Exporter,
    #[error("pairing recovery unavailable")]
    Unavailable,
    #[error("pairing recovery exchange deadline elapsed")]
    Timeout,
}

impl From<PairingRecoveryClientError> for PairingRecoveryProtocolError {
    fn from(_: PairingRecoveryClientError) -> Self {
        Self::Unavailable
    }
}

#[cfg(test)]
mod tests {
    use super::{account_governance_exchange_timeout, checked_governance_body_bytes};
    use crate::{AUTHORITY_TRANSFER_HARD_MAX, HubProtocol, ProtocolLimits};
    use hub_core::account_governance::MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES;

    #[test]
    fn recovery_page_caps_are_bounded() {
        assert_eq!(
            checked_governance_body_bytes(MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES - 1, 1),
            Some(MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES)
        );
        assert_eq!(
            checked_governance_body_bytes(MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES, 1),
            None
        );
        assert_eq!(checked_governance_body_bytes(usize::MAX, 1), None);
    }

    #[test]
    fn recovery_page_exchange_uses_hard_max_but_short_limit_stays_available() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::Pairing);
        assert_eq!(
            account_governance_exchange_timeout(),
            AUTHORITY_TRANSFER_HARD_MAX
        );
        assert_eq!(
            limits.connection_timeout,
            std::time::Duration::from_secs(120)
        );
    }
}
