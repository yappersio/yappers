use std::{future::Future, time::Duration};

use hub_core::{
    account_governance::{
        AccountGovernancePage, AccountGovernanceRequest, MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS,
        MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES, MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES,
        assemble_account_governance_pages,
    },
    codec::{CanonicalBytes, encode_canonical_body},
    control::{PairingBody, PairingControlError},
    ids::{IrohEndpointId, PairingSessionId},
    limits::{PAIRING_COMPARISON_POLL_WAIT_MS, PAIRING_SESSION_CONTROL_TTL_MS, PROFILE_CARD_BYTES},
    manifest_authority::ManifestAuthorityPage,
    message::MessageType,
    pairing::{
        PairingAuthorizationProposal, PairingAuthorizationRequest, PairingComparisonCommit,
        PairingComparisonConfirm, PairingComparisonPending, PairingComparisonReveal,
        PairingConfirmation, PairingInvitationAccepted, PairingInvitationOffer,
        PairingPreAuthorizationTranscript, PairingSessionOffer, PairingSessionSecret,
        derive_pairing_transcript_digest,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapConfirmation, PairingBootstrapEnvelope,
    },
    profile_card::ProfileCard,
    wire::{PairingCarrierKind, PairingConfirmationRole, PairingNonce},
};
use hub_crypto::pairing::{
    PairingComparisonSecret, derive_pairing_comparison, pairing_comparison_commitment,
};
use hub_crypto::{
    CryptoError, DeviceEncryptionKey, EntropySource, PAIRING_EXPORTER_LABEL, PairingExporterSecret,
    VerifiedPairingAuthorizationProposal, open_pairing_bootstrap_confirmation,
    open_pairing_confirmation, pairing_exporter_context, seal_pairing_bootstrap,
    seal_pairing_confirmation, verify_account_governance_request_signature,
    verify_pairing_authorization_proposal,
};
use iroh::{
    endpoint::{ReadError, ReadExactError},
    protocol::AcceptError,
};
use zeroize::Zeroizing;

use crate::resources::AUTHORITY_PAGE_FRAME_TIMEOUT;
use crate::{
    AUTHORITY_TRANSFER_HARD_MAX, AuthenticatedTransportPeer, FrameIoError, HubConnectError,
    HubConnection, HubDialer, HubProtocol, HubProtocolHandler, HubStreamError, IrohEndpoint,
    IrohEndpointAddr, PairingPreAuthorizationResources, PairingPreAuthorizationSessionPermit,
    ProtocolLimits, manifest_authority_exchange_timeout, read_frame, write_wire_body,
};

use crate::resources::STREAM_FINISH_TIMEOUT as FINISH_TIMEOUT;
const EXPORTER_BYTES: usize = 32;
/// P-DEVICE-CAP: the close code an approver ends a pairing with when its account already has
/// its most devices, beside the generic failure code 1. An older joiner reads it as a failure.
pub const PAIRING_DEVICE_LIMIT_CLOSE_CODE: u32 = 2;
/// The joiner's close code for a session whose pre-authorization already finished, so another
/// device of the approving account learns that the code was consumed instead of a generic
/// failure. Code 3 is reserved for the T49 comparison end.
pub const PAIRING_SESSION_FINISHED_CLOSE_CODE: u32 = 4;
/// T49: either side ends the comparison, and with it the whole pairing session.
pub const PAIRING_COMPARISON_ENDED_CLOSE_CODE: u32 = 3;
/// #79: the approver's answer to an invitation offer for a code that is used, cancelled,
/// expired or ended.
pub const PAIRING_INVITATION_ENDED_CLOSE_CODE: u32 = 5;
/// The joiner's close code when its device keystore refused to keep the new device's keys
/// (no keystore, or a locked one), so the approver shows that instead of a generic failure.
pub const PAIRING_JOINER_KEYSTORE_CLOSE_CODE: u32 = 6;

/// Application boundary for QR-secret verification and initiator confirmation.
///
/// `peer` and `exporter_secret` belong to the exact authenticated Iroh
/// connection carrying `transcript` and `approver_confirmation`.
pub trait PairingService: Send + Sync + std::fmt::Debug + 'static {
    type Pending: Send + 'static;
    type PreAuthorizationAdmission: Send + 'static;
    type ComparisonPending: Send + 'static;

    /// Admits a QR transcript before authority pages can consume retained
    /// process memory. Implementations must retain enough state to make
    /// `prepare` consume this exact admission.
    fn admit_pre_authorization(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> impl Future<Output = Result<Self::PreAuthorizationAdmission, PairingServiceError>> + Send;

    /// Releases pre-authorization when authority intake ends before `prepare`
    /// consumes it. This path must not leave a valid session busy until expiry.
    fn abort_pre_authorization(&self, admission: Self::PreAuthorizationAdmission);

    fn prepare(
        &self,
        admission: Self::PreAuthorizationAdmission,
        peer: AuthenticatedTransportPeer,
        transcript: PairingPreAuthorizationTranscript,
        authority_pages: Vec<ManifestAuthorityPage>,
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

    /// P-DEVICE-CAP: the authenticated `peer` closed a connection with
    /// [`PAIRING_DEVICE_LIMIT_CLOSE_CODE`]. Only a session whose approver it is may end on it.
    fn device_limit_reached(&self, peer: AuthenticatedTransportPeer);

    /// Completes the transcript for `session_id` so the handler can bind comparison frames.
    fn comparison_transcript(
        &self,
        peer: AuthenticatedTransportPeer,
        session_id: PairingSessionId,
    ) -> impl Future<Output = Result<PairingPreAuthorizationTranscript, PairingServiceError>> + Send;

    /// Opens X1: verifies the commit against the handoff and returns the initiator nonce.
    fn begin_comparison(
        &self,
        peer: AuthenticatedTransportPeer,
        commit: PairingComparisonCommit,
        exporter: PairingExporterSecret,
    ) -> impl Future<
        Output = Result<(PairingComparisonReveal, Self::ComparisonPending), PairingServiceError>,
    > + Send;

    /// Opens the commitment with the approver nonce and derives the comparison secret.
    fn finish_comparison(
        &self,
        pending: Self::ComparisonPending,
        approver_reveal: PairingComparisonReveal,
    ) -> Result<(), PairingServiceError>;

    /// Releases an unfinished X1; the comparison cannot be re-rolled in this session.
    fn abort_comparison(&self, pending: Self::ComparisonPending);

    /// Handles one X2 frame and answers the joiner's own tag or a pending frame.
    fn confirm_comparison(
        &self,
        peer: AuthenticatedTransportPeer,
        confirm: PairingComparisonConfirm,
    ) -> impl Future<Output = Result<PairingComparisonAnswer, PairingServiceError>> + Send;

    /// The authenticated `peer` closed with [`PAIRING_COMPARISON_ENDED_CLOSE_CODE`].
    fn comparison_ended_by_peer(&self, peer: AuthenticatedTransportPeer);
}

/// The account runtime's X0 endpoint: an existing device answers a `hubjoin:` offer.
pub trait PairingInvitationService: Send + Sync + std::fmt::Debug + 'static {
    fn deliver_offer(
        &self,
        peer: AuthenticatedTransportPeer,
        offer: PairingInvitationOffer,
    ) -> impl Future<Output = Result<PairingInvitationAccepted, PairingServiceError>> + Send;
}

/// The joiner's answer to one X2 comparison confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairingComparisonAnswer {
    Confirmed(PairingComparisonConfirm),
    Pending(PairingComparisonPending),
}

/// One approver-side X2 result: the joiner confirmed (its tag is verified) or is still waiting
/// for its own person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairingComparisonPoll {
    Confirmed(PairingComparisonConfirm),
    Pending(PairingComparisonPending),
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
    ) -> impl Future<Output = Result<(), PairingServiceError>> + Send;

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
    fn accept_activation(
        &self,
        _activation: &hub_core::governance::GovernanceEnvelope,
    ) -> impl Future<Output = bool> + Send {
        async { false }
    }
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
    pre_authorization_resources: PairingPreAuthorizationResources,
}

impl<S> PairingHandler<S> {
    #[must_use]
    pub fn new(service: S) -> Self {
        Self {
            service,
            limits: ProtocolLimits::for_protocol(HubProtocol::Pairing),
            pre_authorization_resources: PairingPreAuthorizationResources::default(),
        }
    }

    #[must_use]
    pub fn with_pre_authorization_resources(
        mut self,
        resources: PairingPreAuthorizationResources,
    ) -> Self {
        self.pre_authorization_resources = resources;
        self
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
        .with_pre_authorization_resources(self.pre_authorization_resources)
    }
}

impl<S: PairingBootstrapService> HubProtocolHandler for PairingHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        crate::connection_observer::tag_unverified_endpoint_purpose(
            connection.remote_id(),
            crate::connection_observer::ConnectionPurpose::pairing(),
        );
        match handle_pairing(
            &connection,
            &self.service,
            &self.pre_authorization_resources,
            self.limits,
        )
        .await
        {
            Ok(()) => Ok(()),
            // A finished session is not a transient failure: tell the second approver that the
            // code was already used, so it shows the same copy as the first device.
            Err(PairingServiceError::SessionFinished) => {
                connection.close(
                    PAIRING_SESSION_FINISHED_CLOSE_CODE.into(),
                    b"pairing session already finished",
                );
                Ok(())
            }
            Err(PairingServiceError::ComparisonEnded) => {
                connection.close(
                    PAIRING_COMPARISON_ENDED_CLOSE_CODE.into(),
                    b"pairing comparison ended",
                );
                Ok(())
            }
            Err(PairingServiceError::KeystoreUnavailable) => {
                connection.close(
                    PAIRING_JOINER_KEYSTORE_CLOSE_CODE.into(),
                    b"pairing joiner keystore unavailable",
                );
                Ok(())
            }
            Err(error) => Err(AcceptError::from_err(error)),
        }
    }
}

async fn handle_pairing<S: PairingBootstrapService>(
    connection: &HubConnection,
    service: &S,
    pre_authorization_resources: &PairingPreAuthorizationResources,
    limits: ProtocolLimits,
) -> Result<(), PairingServiceError> {
    let peer = AuthenticatedTransportPeer::from_connection(connection);
    let (stream, first) = tokio::time::timeout(first_frame_timeout(limits), async {
        let mut stream = accept_pairing_stream(connection, peer, service).await?;
        let first = read_pairing_body(&mut stream, limits).await?;
        Ok::<_, PairingServiceError>((stream, first))
    })
    .await
    .map_err(|_| PairingServiceError::Timeout)??;
    tokio::time::timeout(
        pairing_exchange_timeout(&first, limits),
        handle_pairing_from_first(
            connection,
            peer,
            stream,
            first,
            service,
            pre_authorization_resources,
            limits,
        ),
    )
    .await
    .map_err(|_| PairingServiceError::Timeout)?
}

/// NET-2: how long a pairing connection may take to open its first stream and
/// send its first frame. Every dialer writes its first frame as soon as the
/// connection is up, so a connection that sends nothing (a stranger holding a
/// slot) ends after the handshake allowance and one frame's read time, not the
/// whole exchange's.
pub(super) const fn first_frame_timeout(limits: ProtocolLimits) -> std::time::Duration {
    limits
        .post_alpn_accept_timeout
        .saturating_add(limits.frame_read_timeout)
}

/// The first stream of a pairing connection. A connection its approver closed with
/// [`PAIRING_DEVICE_LIMIT_CLOSE_CODE`] tells the service so.
pub(super) async fn accept_pairing_stream<S: PairingService>(
    connection: &HubConnection,
    peer: AuthenticatedTransportPeer,
    service: &S,
) -> Result<crate::HubBiStream, PairingServiceError> {
    match connection.accept_bi().await {
        Ok(stream) => Ok(stream),
        Err(error) if is_device_limit_close(&error) => {
            service.device_limit_reached(peer);
            Err(PairingServiceError::DeviceLimitReached)
        }
        Err(error) if is_comparison_ended_close(&error) => {
            service.comparison_ended_by_peer(peer);
            Err(PairingServiceError::ComparisonEnded)
        }
        Err(error) => Err(error.into()),
    }
}

fn is_device_limit_close(error: &HubStreamError) -> bool {
    is_application_close(error, PAIRING_DEVICE_LIMIT_CLOSE_CODE)
}

fn is_comparison_ended_close(error: &HubStreamError) -> bool {
    is_application_close(error, PAIRING_COMPARISON_ENDED_CLOSE_CODE)
}

fn is_application_close(error: &HubStreamError, code: u32) -> bool {
    matches!(
        error,
        HubStreamError::Connection(iroh::endpoint::ConnectionError::ApplicationClosed(close))
            if close.error_code.into_inner() == u64::from(code)
    )
}

/// Turns either side's [`PAIRING_COMPARISON_ENDED_CLOSE_CODE`] into the terminal comparison
/// error, whichever read or stream noticed the close.
fn map_comparison_ended(mut error: PairingClientError) -> PairingClientError {
    let closed = match &error {
        PairingClientError::Stream(HubStreamError::Connection(closed)) => closed,
        PairingClientError::Frame(FrameIoError::ReadHeader(ReadExactError::ReadError(
            ReadError::ConnectionLost(closed),
        )))
        | PairingClientError::Frame(FrameIoError::ReadBody(ReadExactError::ReadError(
            ReadError::ConnectionLost(closed),
        ))) => closed,
        _ => return error,
    };
    if matches!(
        closed,
        iroh::endpoint::ConnectionError::ApplicationClosed(close)
            if close.error_code.into_inner() == u64::from(PAIRING_COMPARISON_ENDED_CLOSE_CODE)
    ) {
        error = PairingClientError::ComparisonEnded;
    }
    error
}

/// Turns the joiner's [`PAIRING_SESSION_FINISHED_CLOSE_CODE`] into its own terminal error,
/// whichever read or stream noticed the close.
fn map_session_finished(mut error: PairingClientError) -> PairingClientError {
    let closed = match &error {
        PairingClientError::Stream(HubStreamError::Connection(closed)) => closed,
        PairingClientError::Frame(FrameIoError::ReadHeader(ReadExactError::ReadError(
            ReadError::ConnectionLost(closed),
        )))
        | PairingClientError::Frame(FrameIoError::ReadBody(ReadExactError::ReadError(
            ReadError::ConnectionLost(closed),
        ))) => closed,
        _ => return error,
    };
    if let iroh::endpoint::ConnectionError::ApplicationClosed(close) = closed {
        let code = close.error_code.into_inner();
        if code == u64::from(PAIRING_SESSION_FINISHED_CLOSE_CODE) {
            error = PairingClientError::SessionFinished;
        } else if code == u64::from(PAIRING_JOINER_KEYSTORE_CLOSE_CODE) {
            error = PairingClientError::JoinerKeystoreUnavailable;
        }
    }
    error
}

/// Turns the approver's [`PAIRING_INVITATION_ENDED_CLOSE_CODE`] into its terminal error.
fn map_invitation_ended(mut error: PairingClientError) -> PairingClientError {
    let closed = match &error {
        PairingClientError::Stream(HubStreamError::Connection(closed)) => closed,
        PairingClientError::Frame(FrameIoError::ReadHeader(ReadExactError::ReadError(
            ReadError::ConnectionLost(closed),
        )))
        | PairingClientError::Frame(FrameIoError::ReadBody(ReadExactError::ReadError(
            ReadError::ConnectionLost(closed),
        ))) => closed,
        _ => return error,
    };
    if matches!(
        closed,
        iroh::endpoint::ConnectionError::ApplicationClosed(close)
            if close.error_code.into_inner() == u64::from(PAIRING_INVITATION_ENDED_CLOSE_CODE)
    ) {
        error = PairingClientError::InvitationEnded;
    }
    error
}

pub(super) fn pairing_exchange_timeout(first: &PairingBody, limits: ProtocolLimits) -> Duration {
    if first.control_kind == PairingCarrierKind::BOOTSTRAP_ENVELOPE {
        return account_governance_exchange_timeout();
    }
    if first.control_kind == PairingCarrierKind::PRE_AUTHORIZATION {
        return first
            .decode_pre_authorization()
            .map(|transcript| {
                pre_authorization_exchange_timeout(limits, &transcript.challenge.manifest_authority)
            })
            .unwrap_or(limits.connection_timeout);
    }
    limits.connection_timeout
}

pub(super) const fn account_governance_exchange_timeout() -> Duration {
    AUTHORITY_TRANSFER_HARD_MAX
}

pub(super) const fn can_accept_account_governance_page(buffered_pages: usize) -> bool {
    buffered_pages < MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES
}

pub(super) const fn valid_account_governance_page_count(page_count: usize) -> bool {
    page_count > 0 && page_count <= MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES
}

/// X0: the joining device hands its offer to the existing device's shown code.
pub(super) async fn handle_invitation_offer<I: PairingInvitationService>(
    peer: AuthenticatedTransportPeer,
    mut stream: crate::HubBiStream,
    first: PairingBody,
    service: &I,
    limits: ProtocolLimits,
) -> Result<(), PairingServiceError> {
    let offer = first.decode_invitation_offer()?;
    let accepted = service.deliver_offer(peer, offer.clone()).await?;
    let response = PairingBody::from_invitation_accepted(&offer.offer, &accepted)?;
    write_wire_body(stream.send_mut(), &response, limits.frame_write_timeout).await?;
    stream.require_request_end(FINISH_TIMEOUT).await?;
    stream.finish_response(FINISH_TIMEOUT).await?;
    Ok(())
}

pub(super) async fn handle_pairing_from_first<S: PairingBootstrapService>(
    connection: &HubConnection,
    peer: AuthenticatedTransportPeer,
    mut stream: crate::HubBiStream,
    first: PairingBody,
    service: &S,
    pre_authorization_resources: &PairingPreAuthorizationResources,
    limits: ProtocolLimits,
) -> Result<(), PairingServiceError> {
    match comparison_first_frame(first.control_kind)? {
        Some(ComparisonFirstFrame::Commit) => {
            return handle_comparison_commit(connection, peer, stream, first, service, limits)
                .await;
        }
        Some(ComparisonFirstFrame::Confirm) => {
            return handle_comparison_confirm(peer, stream, first, service, limits).await;
        }
        None => {}
    }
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

    let admission = service.admit_pre_authorization(peer, &transcript).await?;
    let mut admission = PendingPreAuthorization::new(service, admission);
    let mut resource_permit = pre_authorization_resources.try_acquire(peer.endpoint_id())?;
    let authority_pages =
        read_pre_authorization_authority_pages(&mut stream, &transcript, &mut resource_permit)
            .await?;
    let approver_confirmation = read_pairing_body(&mut stream, limits)
        .await?
        .decode_confirmation_for(&transcript)?;
    if approver_confirmation.role != PairingConfirmationRole::APPROVER {
        return Err(PairingServiceError::UnexpectedConfirmationRole);
    }
    let exporter_secret = export_pairing_secret(connection, &transcript)?;
    let prepared = service
        .prepare(
            admission.take(),
            peer,
            transcript.clone(),
            authority_pages,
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
    stream
        .finish_response(crate::resources::finish_timeout(connection))
        .await?;
    pending.acknowledge()?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ComparisonFirstFrame {
    Commit,
    Confirm,
}

/// Only a commit (X1) or a confirmation (X2) may open a comparison connection.
fn comparison_first_frame(
    kind: PairingCarrierKind,
) -> Result<Option<ComparisonFirstFrame>, PairingServiceError> {
    match kind {
        PairingCarrierKind::COMPARISON_COMMIT => Ok(Some(ComparisonFirstFrame::Commit)),
        PairingCarrierKind::COMPARISON_CONFIRM => Ok(Some(ComparisonFirstFrame::Confirm)),
        PairingCarrierKind::COMPARISON_REVEAL
        | PairingCarrierKind::COMPARISON_PENDING
        | PairingCarrierKind::INVITATION_OFFER
        | PairingCarrierKind::INVITATION_ACCEPTED => Err(PairingServiceError::Body(
            PairingControlError::UnexpectedKind,
        )),
        _ => Ok(None),
    }
}

/// X1: the approver commits, the joiner reveals its nonce, the approver opens.
async fn handle_comparison_commit<S: PairingBootstrapService>(
    connection: &HubConnection,
    peer: AuthenticatedTransportPeer,
    mut stream: crate::HubBiStream,
    first: PairingBody,
    service: &S,
    limits: ProtocolLimits,
) -> Result<(), PairingServiceError> {
    let commit = first.decode_comparison_commit()?;
    let transcript = service
        .comparison_transcript(peer, commit.session_id)
        .await?;
    if commit.session_id != transcript.offer.session_id
        || commit.transcript_digest
            != derive_pairing_transcript_digest(&transcript)
                .map_err(|_| PairingServiceError::ComparisonInvalid)?
    {
        return Err(PairingServiceError::ComparisonInvalid);
    }
    let exporter_secret = export_pairing_secret(connection, &transcript)?;
    let (reveal, pending) = service
        .begin_comparison(peer, commit, exporter_secret)
        .await?;
    let mut pending = PendingComparison::new(service, pending);
    let response = PairingBody::from_comparison_reveal(&transcript, &reveal)?;
    write_wire_body(stream.send_mut(), &response, limits.frame_write_timeout).await?;
    let approver_reveal = read_pairing_body(&mut stream, limits)
        .await?
        .decode_comparison_reveal_for(&transcript, PairingConfirmationRole::APPROVER)?;
    stream.require_request_end(FINISH_TIMEOUT).await?;
    pending.finish(approver_reveal)?;
    stream.finish_response(FINISH_TIMEOUT).await?;
    Ok(())
}

/// X2: the approver confirms; the joiner answers with its tag or a pending frame.
async fn handle_comparison_confirm<S: PairingBootstrapService>(
    peer: AuthenticatedTransportPeer,
    mut stream: crate::HubBiStream,
    first: PairingBody,
    service: &S,
    limits: ProtocolLimits,
) -> Result<(), PairingServiceError> {
    let transcript = service
        .comparison_transcript(peer, first.session_id)
        .await?;
    let confirm =
        first.decode_comparison_confirm_for(&transcript, PairingConfirmationRole::APPROVER)?;
    let answer = service.confirm_comparison(peer, confirm).await?;
    let response = match answer {
        PairingComparisonAnswer::Confirmed(confirm) => {
            PairingBody::from_comparison_confirm(&transcript, &confirm)?
        }
        PairingComparisonAnswer::Pending(pending) => {
            PairingBody::from_comparison_pending(&transcript, &pending)?
        }
    };
    write_wire_body(stream.send_mut(), &response, limits.frame_write_timeout).await?;
    stream.require_request_end(FINISH_TIMEOUT).await?;
    stream.finish_response(FINISH_TIMEOUT).await?;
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

    let pages = read_bootstrap_governance_pages(&mut stream, &transcript, &request).await?;
    service
        .verify_bootstrap_pages(pending.get_mut(), pages)
        .await?;
    service.install_bootstrap(pending.get_mut()).await?;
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
    // The source closes its request only after it durably accepts activation, which validates
    // the account's whole governance: as long as its read of this confirmation may take, not
    // a bare close's bound. Cut short, this attempt would end "failed after install" with the
    // source's acceptance still coming, and no install event would ever finish it.
    stream
        .require_request_end(bootstrap_confirmation_read_timeout())
        .await?;
    stream
        .finish_response(crate::resources::finish_timeout(connection))
        .await?;
    pending.acknowledge();
    Ok(())
}

async fn read_bootstrap_governance_pages(
    stream: &mut crate::HubBiStream,
    transcript: &PairingPreAuthorizationTranscript,
    request: &AccountGovernanceRequest,
) -> Result<Vec<AccountGovernancePage>, PairingServiceError> {
    let mut pages = Vec::new();
    let mut envelope_count = 0usize;
    let mut body_bytes = 0usize;
    loop {
        if !can_accept_account_governance_page(pages.len()) {
            return Err(PairingServiceError::GovernancePagesExceeded);
        }
        let body = read_pairing_page_body(stream).await?;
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

async fn read_pre_authorization_authority_pages(
    stream: &mut crate::HubBiStream,
    transcript: &PairingPreAuthorizationTranscript,
    resource_permit: &mut PairingPreAuthorizationSessionPermit,
) -> Result<Vec<ManifestAuthorityPage>, PairingServiceError> {
    let carrier = &transcript.challenge.manifest_authority;
    if !carrier.requires_pages() {
        return Ok(Vec::new());
    }
    let mut reader = super::friend_request::ManifestAuthorityPageReader::new(carrier)
        .map_err(PairingServiceError::Frame)?;
    let mut pages = Vec::new();
    loop {
        let body = read_pairing_page_body(stream).await?;
        resource_permit.reserve_page_bytes(body.payload.len())?;
        let page = body.decode_manifest_authority_page_for(transcript)?;
        let complete = reader.accept(&page).map_err(PairingServiceError::Frame)?;
        pages.push(page);
        if complete {
            hub_core::manifest_authority::assemble_manifest_authority_pages(carrier, &pages)
                .map_err(|_| PairingServiceError::IncompleteGovernancePages)?;
            return Ok(pages);
        }
    }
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

struct PendingPreAuthorization<'a, S: PairingService> {
    service: &'a S,
    admission: Option<S::PreAuthorizationAdmission>,
}

struct PendingComparison<'a, S: PairingService> {
    service: &'a S,
    pending: Option<S::ComparisonPending>,
}

impl<'a, S: PairingService> PendingComparison<'a, S> {
    fn new(service: &'a S, pending: S::ComparisonPending) -> Self {
        Self {
            service,
            pending: Some(pending),
        }
    }

    fn finish(
        &mut self,
        approver_reveal: PairingComparisonReveal,
    ) -> Result<(), PairingServiceError> {
        let pending = self
            .pending
            .take()
            .expect("pairing comparison is consumed once");
        self.service.finish_comparison(pending, approver_reveal)
    }
}

impl<S: PairingService> Drop for PendingComparison<'_, S> {
    fn drop(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.service.abort_comparison(pending);
        }
    }
}

impl<'a, S: PairingService> PendingPreAuthorization<'a, S> {
    fn new(service: &'a S, admission: S::PreAuthorizationAdmission) -> Self {
        Self {
            service,
            admission: Some(admission),
        }
    }

    fn take(&mut self) -> S::PreAuthorizationAdmission {
        self.admission
            .take()
            .expect("pairing pre-authorization is consumed once")
    }
}

impl<S: PairingService> Drop for PendingPreAuthorization<'_, S> {
    fn drop(&mut self) {
        if let Some(admission) = self.admission.take() {
            self.service.abort_pre_authorization(admission);
        }
    }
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

async fn read_pairing_page_body(
    stream: &mut crate::HubBiStream,
) -> Result<PairingBody, FrameIoError> {
    read_frame(
        stream.recv_mut(),
        &[MessageType::Pairing],
        AUTHORITY_PAGE_FRAME_TIMEOUT,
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
        self.confirm_with_authority_pages(
            endpoint,
            destination,
            transcript,
            &[],
            session_secret,
            approver_encryption_key,
            entropy,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn confirm_with_authority_pages(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        transcript: &PairingPreAuthorizationTranscript,
        authority_pages: &[ManifestAuthorityPage],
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

        let destination_id = destination.id;
        let connection = self.dialer.connect(endpoint, destination).await?;
        if connection.remote_id() != expected_initiator {
            connection.close(1u8.into(), b"pairing failed");
            return Err(PairingClientError::EndpointMismatch);
        }
        let result = match tokio::time::timeout(
            pre_authorization_exchange_timeout(
                self.dialer.limits(),
                &transcript.challenge.manifest_authority,
            ),
            exchange_pairing(
                &connection,
                transcript,
                authority_pages,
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
        let result = result.map_err(map_session_finished);
        if result.is_ok() {
            crate::connection_observer::tag_unverified_endpoint_purpose(
                destination_id,
                crate::connection_observer::ConnectionPurpose::pairing(),
            );
        }
        close_pairing_result(&connection, result, b"pairing confirmation complete").await
    }

    /// X0: one invitation offer to the endpoint named by a `hubjoin:` code; the approver
    /// answers with the offer's application digest.
    pub async fn deliver_invitation_offer(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        offer: &PairingSessionOffer,
    ) -> Result<PairingInvitationAccepted, PairingClientError> {
        offer.validate_shape()?;
        if offer.mode != hub_core::wire::PairingMode::INVITATION {
            return Err(PairingClientError::Shape(
                hub_core::pairing::PairingShapeError::UnknownMode(offer.mode.code()),
            ));
        }
        let expected_initiator = iroh_endpoint_id(offer.initiator_endpoint_id)
            .map_err(|_| PairingClientError::EndpointMismatch)?;
        if endpoint.id() != expected_initiator {
            return Err(PairingClientError::EndpointMismatch);
        }
        let expected_approver = destination.id;
        let body = PairingBody::from_invitation_offer(&PairingInvitationOffer {
            version: hub_core::wire::WireVersion::new(),
            offer: offer.clone(),
            ext: Default::default(),
        })?;
        let connection = self.dialer.connect(endpoint, destination).await?;
        if connection.remote_id() != expected_approver {
            connection.close(1u8.into(), b"pairing invitation endpoint mismatch");
            return Err(PairingClientError::EndpointMismatch);
        }
        let result = match tokio::time::timeout(self.dialer.limits().connection_timeout, async {
            let mut stream = connection.open_bi().await?;
            write_wire_body(
                stream.send_mut(),
                &body,
                self.dialer.limits().frame_write_timeout,
            )
            .await?;
            stream.finish_request()?;
            let accepted = read_pairing_body(&mut stream, self.dialer.limits())
                .await?
                .decode_invitation_accepted_for(offer)?;
            stream.require_response_end(FINISH_TIMEOUT).await?;
            Ok(accepted)
        })
        .await
        {
            Ok(result) => result,
            Err(_) => Err(PairingClientError::Timeout),
        };
        let result = result.map_err(map_invitation_ended);
        match &result {
            Ok(_) => connection.close(0u8.into(), b"pairing invitation complete"),
            Err(_) => connection.close(1u8.into(), b"pairing invitation failed"),
        }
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
            connection.close(1u8.into(), b"pairing failed");
            return Err(PairingClientError::EndpointMismatch);
        }
        let result = match tokio::time::timeout(
            account_governance_exchange_timeout(),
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
        close_pairing_result(&connection, result, b"pairing bootstrap complete").await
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
        result.map_err(map_session_finished)
    }

    /// X1: commit to a fresh approver nonce, reveal both nonces, and derive the words.
    pub async fn compare(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        transcript: &PairingPreAuthorizationTranscript,
        approver_profile: Option<&ProfileCard>,
        entropy: &mut impl EntropySource,
    ) -> Result<PairingComparisonSecret, PairingClientError> {
        transcript.validate_shape()?;
        let expected_initiator = iroh_endpoint_id(transcript.offer.initiator_endpoint_id)
            .map_err(|_| PairingClientError::EndpointMismatch)?;
        let expected_approver = iroh_endpoint_id(transcript.challenge.approver_endpoint_id)
            .map_err(|_| PairingClientError::EndpointMismatch)?;
        if destination.id != expected_initiator || endpoint.id() != expected_approver {
            return Err(PairingClientError::EndpointMismatch);
        }
        let digest = derive_pairing_transcript_digest(transcript)
            .map_err(|_| PairingClientError::ComparisonInvalid)?;
        let mut approver_nonce_bytes = [0_u8; 32];
        entropy
            .fill(&mut approver_nonce_bytes)
            .map_err(CryptoError::from)?;
        if approver_nonce_bytes.iter().all(|byte| *byte == 0) {
            return Err(PairingClientError::ComparisonInvalid);
        }
        let approver_nonce = PairingNonce::from_bytes(approver_nonce_bytes);
        let commit = PairingComparisonCommit {
            version: hub_core::wire::WireVersion::new(),
            session_id: transcript.offer.session_id,
            transcript_digest: digest,
            commitment: pairing_comparison_commitment(
                transcript.offer.session_id,
                digest,
                approver_nonce,
            ),
            approver_profile: approver_profile
                .map(CanonicalBytes::<ProfileCard, PROFILE_CARD_BYTES>::from_value)
                .transpose()
                .map_err(|_| PairingClientError::ComparisonInvalid)?,
            ext: Default::default(),
        };
        let commit_body = PairingBody::from_comparison_commit(transcript, &commit)?;

        let connection = self.dialer.connect(endpoint, destination).await?;
        if connection.remote_id() != expected_initiator {
            connection.close(1u8.into(), b"pairing comparison endpoint mismatch");
            return Err(PairingClientError::EndpointMismatch);
        }
        let result = match tokio::time::timeout(self.dialer.limits().connection_timeout, async {
            let exporter_secret = export_pairing_secret(&connection, transcript)?;
            let approver_reveal = PairingComparisonReveal {
                version: hub_core::wire::WireVersion::new(),
                session_id: transcript.offer.session_id,
                transcript_digest: digest,
                role: PairingConfirmationRole::APPROVER,
                nonce: approver_nonce,
                ext: Default::default(),
            };
            let mut stream = connection.open_bi().await?;
            write_wire_body(
                stream.send_mut(),
                &commit_body,
                self.dialer.limits().frame_write_timeout,
            )
            .await?;
            let revealed = read_pairing_body(&mut stream, self.dialer.limits())
                .await?
                .decode_comparison_reveal_for(transcript, PairingConfirmationRole::INITIATOR)?;
            let approver_body = PairingBody::from_comparison_reveal(transcript, &approver_reveal)?;
            write_wire_body(
                stream.send_mut(),
                &approver_body,
                self.dialer.limits().frame_write_timeout,
            )
            .await?;
            stream.finish_request()?;
            stream.require_response_end(FINISH_TIMEOUT).await?;
            derive_pairing_comparison(
                &exporter_secret,
                transcript,
                &commit,
                &revealed.nonce,
                &approver_nonce,
            )
            .map_err(|_| PairingClientError::ComparisonInvalid)
        })
        .await
        {
            Ok(result) => result,
            Err(_) => Err(PairingClientError::Timeout),
        };
        let result = result.map_err(map_comparison_ended);
        connection.close(0u8.into(), b"pairing comparison complete");
        result
    }

    /// One X2: send the approver's tag, then read the joiner's tag or a pending frame.
    pub async fn confirm_comparison(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        transcript: &PairingPreAuthorizationTranscript,
        secret: &PairingComparisonSecret,
    ) -> Result<PairingComparisonPoll, PairingClientError> {
        transcript.validate_shape()?;
        let expected_initiator = iroh_endpoint_id(transcript.offer.initiator_endpoint_id)
            .map_err(|_| PairingClientError::EndpointMismatch)?;
        let expected_approver = iroh_endpoint_id(transcript.challenge.approver_endpoint_id)
            .map_err(|_| PairingClientError::EndpointMismatch)?;
        if destination.id != expected_initiator || endpoint.id() != expected_approver {
            return Err(PairingClientError::EndpointMismatch);
        }
        let digest = derive_pairing_transcript_digest(transcript)
            .map_err(|_| PairingClientError::ComparisonInvalid)?;
        let tag = secret
            .confirmation(PairingConfirmationRole::APPROVER, transcript)
            .map_err(|_| PairingClientError::ComparisonInvalid)?;
        let confirm = PairingComparisonConfirm {
            version: hub_core::wire::WireVersion::new(),
            session_id: transcript.offer.session_id,
            transcript_digest: digest,
            role: PairingConfirmationRole::APPROVER,
            tag,
            ext: Default::default(),
        };
        let confirm_body = PairingBody::from_comparison_confirm(transcript, &confirm)?;
        let connection = self.dialer.connect(endpoint, destination).await?;
        if connection.remote_id() != expected_initiator {
            connection.close(1u8.into(), b"pairing comparison endpoint mismatch");
            return Err(PairingClientError::EndpointMismatch);
        }
        let result = match tokio::time::timeout(
            Duration::from_millis(PAIRING_COMPARISON_POLL_WAIT_MS)
                .saturating_add(self.dialer.limits().frame_read_timeout),
            async {
                let mut stream = connection.open_bi().await?;
                write_wire_body(
                    stream.send_mut(),
                    &confirm_body,
                    self.dialer.limits().frame_write_timeout,
                )
                .await?;
                stream.finish_request()?;
                let response = read_pairing_body(&mut stream, self.dialer.limits()).await?;
                let answer = match response.control_kind {
                    PairingCarrierKind::COMPARISON_CONFIRM => {
                        let confirm = response.decode_comparison_confirm_for(
                            transcript,
                            PairingConfirmationRole::INITIATOR,
                        )?;
                        secret
                            .verify_confirmation(
                                PairingConfirmationRole::INITIATOR,
                                transcript,
                                &confirm.tag,
                            )
                            .map_err(|_| PairingClientError::ComparisonInvalid)?;
                        PairingComparisonPoll::Confirmed(confirm)
                    }
                    PairingCarrierKind::COMPARISON_PENDING => PairingComparisonPoll::Pending(
                        response.decode_comparison_pending_for(transcript)?,
                    ),
                    _ => return Err(PairingClientError::ComparisonInvalid),
                };
                stream.require_response_end(FINISH_TIMEOUT).await?;
                Ok(answer)
            },
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(PairingClientError::Timeout),
        };
        let result = result.map_err(map_comparison_ended);
        connection.close(0u8.into(), b"pairing comparison poll complete");
        result
    }

    /// Ends the comparison and the session by closing with
    /// [`PAIRING_COMPARISON_ENDED_CLOSE_CODE`].
    pub async fn end_comparison(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        transcript: &PairingPreAuthorizationTranscript,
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
            connection.close(1u8.into(), b"pairing comparison endpoint mismatch");
            return Err(PairingClientError::EndpointMismatch);
        }
        connection.close(
            PAIRING_COMPARISON_ENDED_CLOSE_CODE.into(),
            b"pairing comparison ended",
        );
        let _ = tokio::time::timeout(FINISH_TIMEOUT, connection.closed()).await;
        Ok(())
    }

    /// P-DEVICE-CAP: tells the joiner of `transcript` that this account already has its most
    /// devices, by closing a connection with [`PAIRING_DEVICE_LIMIT_CLOSE_CODE`].
    pub async fn refuse_for_device_limit(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        transcript: &PairingPreAuthorizationTranscript,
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
        connection.close(
            PAIRING_DEVICE_LIMIT_CLOSE_CODE.into(),
            b"pairing device limit reached",
        );
        // The close leaves with the endpoint; waiting for it keeps the refusal from racing a
        // shutdown of this side.
        let _ = tokio::time::timeout(FINISH_TIMEOUT, connection.closed()).await;
        Ok(())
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
    authority_pages: &[ManifestAuthorityPage],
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
    if transcript.challenge.manifest_authority.requires_pages() == authority_pages.is_empty() {
        return Err(PairingClientError::IncompleteGovernancePages);
    }
    for page in authority_pages {
        let body = PairingBody::from_manifest_authority_page(transcript, page)?;
        write_wire_body(stream.send_mut(), &body, AUTHORITY_PAGE_FRAME_TIMEOUT).await?;
    }
    write_wire_body(
        stream.send_mut(),
        &confirmation_body,
        limits.frame_write_timeout,
    )
    .await?;

    let initiator_confirmation = read_frame(
        stream.recv_mut(),
        &[MessageType::Pairing],
        pairing_confirmation_read_timeout(limits, &transcript.challenge.manifest_authority),
    )
    .await?
    .decode::<PairingBody>()?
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
        .authorized_target()
        .map_err(|_| PairingClientError::BootstrapBundleMismatch)?;
    if target.device_id != transcript.offer.initiator_device_id
        || target.device_generation != transcript.offer.proposed_device_generation
        || target.iroh_endpoint_id != transcript.offer.initiator_endpoint_id
    {
        return Err(PairingClientError::BootstrapBundleMismatch);
    }
    verify_account_governance_request_signature(target.signing_public_key, &request)?;

    let pages = provider
        .governance_pages(&request)
        .await
        .ok_or(PairingClientError::GovernanceProviderRejected)?;
    validate_bootstrap_governance_pages(&request, &pages)?;
    for page in &pages {
        let body =
            PairingBody::from_account_governance_page_for_request(transcript, &request, page)?;
        write_wire_body(stream.send_mut(), &body, AUTHORITY_PAGE_FRAME_TIMEOUT).await?;
    }
    let confirmation = read_frame(
        stream.recv_mut(),
        &[MessageType::Pairing],
        bootstrap_confirmation_read_timeout(),
    )
    .await?
    .decode::<PairingBody>()?
    .decode_bootstrap_confirmation_for_envelope(transcript, &envelope)?;
    open_pairing_bootstrap_confirmation(
        approver_encryption_key,
        session_secret,
        &exporter_secret,
        transcript,
        &envelope,
        &confirmation,
    )?;
    if !provider.accept_activation(&confirmation.activation).await {
        return Err(PairingClientError::GovernanceProviderRejected);
    }
    stream.finish_request()?;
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
    if !valid_account_governance_page_count(pages.len()) {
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
        .filter(|total| *total <= MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES)
}

fn pairing_confirmation_read_timeout(
    limits: ProtocolLimits,
    authority: &hub_core::manifest_authority::ManifestAuthorityCarrier,
) -> Duration {
    if authority.requires_pages() {
        pre_authorization_exchange_timeout(limits, authority)
    } else {
        limits.frame_read_timeout
    }
}

fn pre_authorization_exchange_timeout(
    limits: ProtocolLimits,
    authority: &hub_core::manifest_authority::ManifestAuthorityCarrier,
) -> Duration {
    if authority.requires_pages() {
        manifest_authority_exchange_timeout(limits, authority)
            .min(Duration::from_millis(PAIRING_SESSION_CONTROL_TTL_MS))
    } else {
        limits.connection_timeout
    }
}

const fn bootstrap_confirmation_read_timeout() -> Duration {
    account_governance_exchange_timeout()
}

/// Ends a pairing connection. On success the server closes first, once it saw this side
/// acknowledge its response: closing here at once could beat that acknowledgement, and the
/// server would then drop what it acknowledges while this side reports success.
async fn close_pairing_result(
    connection: &HubConnection,
    result: Result<(), PairingClientError>,
    success_reason: &'static [u8],
) -> Result<(), PairingClientError> {
    match result {
        Ok(()) => {
            let _ = tokio::time::timeout(
                crate::resources::finish_timeout(connection),
                connection.closed(),
            )
            .await;
            connection.close(0u8.into(), success_reason);
            Ok(())
        }
        Err(error) => {
            connection.close(1u8.into(), b"pairing failed");
            Err(error)
        }
    }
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
        ComparisonFirstFrame, PAIRING_INVITATION_ENDED_CLOSE_CODE,
        PAIRING_JOINER_KEYSTORE_CLOSE_CODE, PAIRING_SESSION_FINISHED_CLOSE_CODE,
        PairingBootstrapDelivery, PairingClientError, PairingComparisonAnswer,
        PairingResponseDelivery, PairingService, PairingServiceError, PendingFinalize,
        bootstrap_confirmation_read_timeout, can_accept_account_governance_page,
        checked_governance_body_bytes, comparison_first_frame, failed_bootstrap_delivery,
        map_invitation_ended, map_session_finished, pairing_confirmation_read_timeout,
        pairing_exchange_timeout, pre_authorization_exchange_timeout,
        valid_account_governance_page_count,
    };
    use crate::{
        AUTHORITY_TRANSFER_HARD_MAX, AuthenticatedTransportPeer, HubProtocol, HubStreamError,
        ProtocolLimits,
    };
    use hub_core::bounded::BoundedString;
    use hub_core::{
        account_governance::{
            MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES, MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES,
        },
        control::{ControlPayload, PairingBody, PairingControlError},
        governance::GovernanceRefs,
        ids::{
            AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestAuthorityBindingId,
            ManifestId, PacketId, PairingSessionId,
        },
        limits::PAIRING_QR_VISIBLE_CHARS,
        limits::PAIRING_SESSION_CONTROL_TTL_MS,
        manifest::ManifestProofBytes,
        manifest_authority::{
            ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
            ManifestAuthorityCommitment, ManifestAuthorityPage, ManifestAuthoritySubject,
        },
        pairing::{
            PairingAuthorizationProposal, PairingAuthorizationRequest, PairingComparisonCommit,
            PairingComparisonConfirm, PairingComparisonReveal, PairingConfirmation,
            PairingDirectAddresses, PairingInvitationAccepted, PairingInvitationOffer,
            PairingPreAuthorizationTranscript, PairingRelayUrls, PairingSessionOffer,
            derive_pairing_offer_digest,
        },
        wire::{
            Ed25519PublicKey, Ed25519Signature, PairingCarrierKind, PairingMode, PairingNonce,
            PairingOfferDigest, WireVersion, X25519PublicKey,
        },
    };
    use hub_crypto::PairingExporterSecret;
    use std::{sync::Mutex, time::Duration};

    fn pairing_body(kind: PairingCarrierKind) -> PairingBody {
        PairingBody {
            ext: Default::default(),
            version: WireVersion::new(),
            control_kind: kind,
            session_id: PairingSessionId::from_bytes([1; 16]),
            expires_at_ms: 1,
            schema_version: 1,
            payload: ControlPayload::new(Vec::new()).unwrap(),
        }
    }

    fn authority(inline: bool, closure_bytes: u32) -> ManifestAuthorityCarrier {
        ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: ManifestAuthorityBinding {
                version: WireVersion::new(),
                binding_id: ManifestAuthorityBindingId::from_bytes([5; 32]),
                unsigned: ManifestAuthorityBindingUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    subject: ManifestAuthoritySubject::Packet(PacketId::from_bytes([6; 32])),
                    signer_device_id: DeviceId::from_bytes([7; 32]),
                    signer_device_generation: 1,
                    commitment: ManifestAuthorityCommitment {
                        version: WireVersion::new(),
                        account_id: AccountId::from_bytes([1; 32]),
                        target_manifest_id: ManifestId::from_bytes([2; 32]),
                        target_manifest_generation: 1,
                        target_governance_heads: GovernanceRefs::new(vec![
                            GovernanceOpId::from_bytes([3; 32]),
                        ])
                        .unwrap(),
                        evidence_set_hash:
                            hub_core::ids::ManifestAuthorityEvidenceSetHash::from_bytes([4; 32]),
                        operation_count: 1,
                        aggregate_closure_byte_count: closure_bytes,
                    },
                },
                device_signature: Ed25519Signature::from_bytes([8; 64]),
            },
            inline_manifest_proof: inline.then(|| ManifestProofBytes::new(vec![9]).unwrap()),
        }
    }

    #[derive(Debug, Default)]
    struct FinalizeRecorder {
        deliveries: Mutex<Vec<PairingResponseDelivery>>,
    }

    impl PairingService for FinalizeRecorder {
        type Pending = ();
        type PreAuthorizationAdmission = ();
        type ComparisonPending = ();

        async fn admit_pre_authorization(
            &self,
            _: AuthenticatedTransportPeer,
            _: &PairingPreAuthorizationTranscript,
        ) -> Result<Self::PreAuthorizationAdmission, PairingServiceError> {
            Err(PairingServiceError::Rejected)
        }

        fn abort_pre_authorization(&self, _: Self::PreAuthorizationAdmission) {}

        async fn prepare(
            &self,
            _: Self::PreAuthorizationAdmission,
            _: AuthenticatedTransportPeer,
            _: PairingPreAuthorizationTranscript,
            _: Vec<ManifestAuthorityPage>,
            _: PairingExporterSecret,
            _: PairingConfirmation,
        ) -> Result<super::PreparedPairingResponse<Self::Pending>, PairingServiceError> {
            Err(PairingServiceError::Rejected)
        }

        fn finalize(
            &self,
            _: Self::Pending,
            delivery: PairingResponseDelivery,
        ) -> Result<(), PairingServiceError> {
            self.deliveries.lock().unwrap().push(delivery);
            Ok(())
        }

        async fn authorization_proposal(
            &self,
            _: AuthenticatedTransportPeer,
            _: PairingAuthorizationRequest,
        ) -> Result<PairingAuthorizationProposal, PairingServiceError> {
            Err(PairingServiceError::Rejected)
        }

        fn device_limit_reached(&self, _: AuthenticatedTransportPeer) {}

        async fn comparison_transcript(
            &self,
            _: AuthenticatedTransportPeer,
            _: PairingSessionId,
        ) -> Result<PairingPreAuthorizationTranscript, PairingServiceError> {
            Err(PairingServiceError::Rejected)
        }

        async fn begin_comparison(
            &self,
            _: AuthenticatedTransportPeer,
            _: PairingComparisonCommit,
            _: PairingExporterSecret,
        ) -> Result<(PairingComparisonReveal, Self::ComparisonPending), PairingServiceError>
        {
            Err(PairingServiceError::Rejected)
        }

        fn finish_comparison(
            &self,
            _: Self::ComparisonPending,
            _: PairingComparisonReveal,
        ) -> Result<(), PairingServiceError> {
            Ok(())
        }

        fn abort_comparison(&self, _: Self::ComparisonPending) {}

        async fn confirm_comparison(
            &self,
            _: AuthenticatedTransportPeer,
            _: PairingComparisonConfirm,
        ) -> Result<PairingComparisonAnswer, PairingServiceError> {
            Err(PairingServiceError::Rejected)
        }

        fn comparison_ended_by_peer(&self, _: AuthenticatedTransportPeer) {}
    }

    #[test]
    fn pairing_timeout_selects_hard_max_only_for_page_bearing_bootstrap() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::Pairing);
        assert_eq!(
            pairing_exchange_timeout(
                &pairing_body(PairingCarrierKind::BOOTSTRAP_ENVELOPE),
                limits,
            ),
            AUTHORITY_TRANSFER_HARD_MAX
        );
        assert_eq!(
            pairing_exchange_timeout(
                &pairing_body(PairingCarrierKind::AUTHORIZATION_REQUEST),
                limits,
            ),
            limits.connection_timeout
        );
    }

    #[test]
    fn confirmation_timeout_extends_only_for_paged_authority() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::Pairing);
        let paged = authority(false, 1);
        let inline = authority(true, 1);

        assert_eq!(
            pairing_confirmation_read_timeout(limits, &paged),
            pre_authorization_exchange_timeout(limits, &paged)
        );
        assert_eq!(
            pairing_confirmation_read_timeout(limits, &inline),
            limits.frame_read_timeout
        );
    }

    #[test]
    fn paged_pre_authorization_timeout_is_capped_at_session_control_ttl() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::Pairing);
        let paged = authority(false, u32::MAX);
        let inline = authority(true, 1);
        let cap = Duration::from_millis(PAIRING_SESSION_CONTROL_TTL_MS);

        assert!(crate::manifest_authority_exchange_timeout(limits, &paged) > cap);
        assert_eq!(pre_authorization_exchange_timeout(limits, &paged), cap);
        assert_eq!(
            pre_authorization_exchange_timeout(limits, &inline),
            limits.connection_timeout
        );
    }

    #[test]
    fn bootstrap_confirmation_timeout_uses_finite_governance_budget() {
        assert_eq!(
            bootstrap_confirmation_read_timeout(),
            AUTHORITY_TRANSFER_HARD_MAX
        );
    }

    #[test]
    fn cancellation_before_valid_completion_fails_pending_handoff() {
        let service = FinalizeRecorder::default();
        let pending = PendingFinalize::new(&service, ());

        drop(pending);

        assert_eq!(
            *service.deliveries.lock().unwrap(),
            vec![PairingResponseDelivery::Failed]
        );
    }

    #[test]
    fn account_governance_page_cap_rejects_before_next_page_buffering() {
        assert!(can_accept_account_governance_page(
            MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES - 1
        ));
        assert!(!can_accept_account_governance_page(
            MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES
        ));
        assert!(valid_account_governance_page_count(
            MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES
        ));
        assert!(!valid_account_governance_page_count(
            MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES + 1
        ));
        assert!(!valid_account_governance_page_count(0));
    }

    #[test]
    fn governance_stream_byte_budget_is_exact() {
        assert_eq!(
            checked_governance_body_bytes(MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES - 1, 1,),
            Some(MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES)
        );
        assert_eq!(
            checked_governance_body_bytes(MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES, 1),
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

    #[test]
    fn comparison_frames_are_refused_as_first_frames_of_other_steps() {
        assert_eq!(
            comparison_first_frame(PairingCarrierKind::COMPARISON_COMMIT).unwrap(),
            Some(ComparisonFirstFrame::Commit)
        );
        assert_eq!(
            comparison_first_frame(PairingCarrierKind::COMPARISON_CONFIRM).unwrap(),
            Some(ComparisonFirstFrame::Confirm)
        );
        for kind in [
            PairingCarrierKind::COMPARISON_REVEAL,
            PairingCarrierKind::COMPARISON_PENDING,
        ] {
            assert!(matches!(
                comparison_first_frame(kind),
                Err(PairingServiceError::Body(
                    PairingControlError::UnexpectedKind
                ))
            ));
        }
        assert_eq!(
            comparison_first_frame(PairingCarrierKind::PRE_AUTHORIZATION).unwrap(),
            None
        );
    }

    fn invitation_offer() -> PairingSessionOffer {
        PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::INVITATION,
            session_id: PairingSessionId::from_bytes([31; 16]),
            expires_at_ms: 300_001,
            initiator_endpoint_id: IrohEndpointId::from_bytes([32; 32]),
            initiator_device_id: DeviceId::from_bytes([33; 32]),
            proposed_device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes([34; 32]),
            encryption_public_key: X25519PublicKey::from_bytes([35; 32]),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::new("127.0.0.1:4042".to_owned()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([36; 32]),
        }
    }

    #[test]
    fn invitation_offer_is_answered_with_its_digest() {
        let offer = invitation_offer();
        let carrier = PairingBody::from_invitation_offer(&PairingInvitationOffer {
            version: WireVersion::new(),
            offer: offer.clone(),
            ext: Default::default(),
        })
        .unwrap();
        assert_eq!(carrier.decode_invitation_offer().unwrap().offer, offer);
        assert!(carrier.payload.len() <= PAIRING_QR_VISIBLE_CHARS);
        let accepted = PairingInvitationAccepted::for_offer(&offer).unwrap();
        assert_eq!(
            accepted.offer_digest,
            derive_pairing_offer_digest(&offer).unwrap()
        );
        let response = PairingBody::from_invitation_accepted(&offer, &accepted).unwrap();
        assert_eq!(
            response.decode_invitation_accepted_for(&offer).unwrap(),
            accepted
        );
        let mut wrong = offer;
        wrong.initiator_nonce = PairingNonce::from_bytes([37; 32]);
        assert!(response.decode_invitation_accepted_for(&wrong).is_err());
        let mut wrong = PairingInvitationAccepted::for_offer(&wrong).unwrap();
        assert_ne!(wrong.offer_digest, accepted.offer_digest);
        wrong.session_id = PairingSessionId::from_bytes([38; 16]);
        assert_eq!(
            PairingBody::from_invitation_accepted(&invitation_offer(), &wrong),
            Err(PairingControlError::InvalidPayload)
        );
        assert_eq!(
            PairingOfferDigest::BYTE_LEN,
            32,
            "the offer digest is a fixed 32-byte wire type"
        );
    }

    #[test]
    fn invitation_ended_close_code_maps_to_the_terminal_error() {
        use iroh::endpoint::{ApplicationClose, ConnectionError};

        let ended = || {
            ConnectionError::ApplicationClosed(ApplicationClose {
                error_code: PAIRING_INVITATION_ENDED_CLOSE_CODE.into(),
                reason: b"pairing invitation ended".to_vec().into(),
            })
        };
        assert!(matches!(
            map_invitation_ended(PairingClientError::Stream(HubStreamError::Connection(
                ended()
            ))),
            PairingClientError::InvitationEnded
        ));
        let other = ConnectionError::ApplicationClosed(ApplicationClose {
            error_code: 4u8.into(),
            reason: b"pairing session already finished".to_vec().into(),
        });
        assert!(matches!(
            map_invitation_ended(PairingClientError::Stream(HubStreamError::Connection(
                other
            ))),
            PairingClientError::Stream(_)
        ));
    }

    #[test]
    fn invitation_offer_on_the_account_handler_uses_the_connection_timeout() {
        use hub_core::{
            bounded::BoundedString,
            ids::{DeviceId, IrohEndpointId, PairingSessionId},
            limits::{DIRECT_ADDRESS_STRING_BYTES, PAIRING_INVITATION_DELIVERY_WINDOW_MS},
            pairing::{
                PairingDirectAddresses, PairingInvitationOffer, PairingRelayUrls,
                PairingSessionOffer,
            },
            wire::{Ed25519PublicKey, PairingMode, PairingNonce, WireVersion, X25519PublicKey},
        };

        let offer = PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::INVITATION,
            session_id: PairingSessionId::from_bytes([0x31; 16]),
            expires_at_ms: 300_000,
            initiator_endpoint_id: IrohEndpointId::from_bytes([0x32; 32]),
            initiator_device_id: DeviceId::from_bytes([0x33; 32]),
            proposed_device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes([0x34; 32]),
            encryption_public_key: X25519PublicKey::from_bytes([0x35; 32]),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4043".to_owned())
                    .unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([0x36; 32]),
        };
        let body = PairingBody::from_invitation_offer(&PairingInvitationOffer {
            version: WireVersion::new(),
            offer,
            ext: Default::default(),
        })
        .unwrap();
        let limits = ProtocolLimits::for_protocol(HubProtocol::Pairing);
        assert_eq!(
            pairing_exchange_timeout(&body, limits),
            limits.connection_timeout,
            "X0 on the account handler is bounded by the connection timeout, not the joiner's window"
        );
        assert_ne!(
            limits.connection_timeout,
            Duration::from_millis(PAIRING_INVITATION_DELIVERY_WINDOW_MS)
        );
    }

    #[test]
    fn joiner_handler_refuses_invitation_frames_as_first_frames() {
        for kind in [
            PairingCarrierKind::INVITATION_OFFER,
            PairingCarrierKind::INVITATION_ACCEPTED,
        ] {
            assert!(matches!(
                comparison_first_frame(kind),
                Err(PairingServiceError::Body(
                    PairingControlError::UnexpectedKind
                ))
            ));
        }
    }

    #[test]
    fn session_finished_close_maps_to_the_used_code_error() {
        use iroh::endpoint::{ApplicationClose, ConnectionError};

        let finished = || {
            ConnectionError::ApplicationClosed(ApplicationClose {
                error_code: PAIRING_SESSION_FINISHED_CLOSE_CODE.into(),
                reason: b"pairing session already finished".to_vec().into(),
            })
        };
        assert!(matches!(
            map_session_finished(PairingClientError::Stream(HubStreamError::Connection(
                finished()
            ))),
            PairingClientError::SessionFinished
        ));
        let other = ConnectionError::ApplicationClosed(ApplicationClose {
            error_code: 1u8.into(),
            reason: b"pairing failed".to_vec().into(),
        });
        assert!(matches!(
            map_session_finished(PairingClientError::Stream(HubStreamError::Connection(
                other
            ))),
            PairingClientError::Stream(_)
        ));
    }

    /// Cross-machine swarm: a joiner whose keystore refused its keys closes with its own code,
    /// which the approver reads as that, never as a generic failure.
    #[test]
    fn joiner_keystore_close_maps_to_its_own_error() {
        use iroh::endpoint::{ApplicationClose, ConnectionError};

        let closed = ConnectionError::ApplicationClosed(ApplicationClose {
            error_code: PAIRING_JOINER_KEYSTORE_CLOSE_CODE.into(),
            reason: b"pairing joiner keystore unavailable".to_vec().into(),
        });
        assert!(matches!(
            map_session_finished(PairingClientError::Stream(HubStreamError::Connection(
                closed
            ))),
            PairingClientError::JoinerKeystoreUnavailable
        ));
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
    Resource(#[from] crate::ProtocolResourceError),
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
    /// The joiner's device keystore refused to keep its keys (none, or locked); the joiner
    /// closes with [`PAIRING_JOINER_KEYSTORE_CLOSE_CODE`].
    #[error("the joining device's keystore is unavailable or locked")]
    KeystoreUnavailable,
    #[error("pairing session already finished")]
    SessionFinished,
    #[error("pairing comparison ended")]
    ComparisonEnded,
    #[error("pairing invitation ended")]
    InvitationEnded,
    #[error("pairing comparison proof is invalid")]
    ComparisonInvalid,
    #[error("the approver's account already has its most devices")]
    DeviceLimitReached,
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
    #[error("pairing session already finished")]
    SessionFinished,
    /// The joiner closed with [`PAIRING_JOINER_KEYSTORE_CLOSE_CODE`].
    #[error("the joining device's keystore is unavailable or locked")]
    JoinerKeystoreUnavailable,
    #[error("pairing comparison ended")]
    ComparisonEnded,
    #[error("pairing invitation ended")]
    InvitationEnded,
    #[error("pairing comparison proof is invalid")]
    ComparisonInvalid,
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
