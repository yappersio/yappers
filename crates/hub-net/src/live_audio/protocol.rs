use std::{fmt, future::Future, sync::Arc};

use hub_core::ids::IrohEndpointId;
use iroh::{Endpoint, EndpointAddr, protocol::AcceptError};

use crate::{AuthenticatedTransportPeer, HubBiStream, HubConnection, HubDialer, HubProtocol};

use super::handshake::{
    AudioHandshakeAttempt, AudioHandshakeError, AudioHandshakeReplayCache,
    AudioSessionInitiatorAuth, AudioSessionResponderAuth, EstablishedAudioSession,
    PreparedAudioResponder, establish_initiator, establish_responder,
};
use super::{AudioSessionHello, AudioSessionProof, AudioSessionTranscript};
use hub_crypto::AudioSessionExporterSecret;

pub trait LiveAudioResponderService: Send + Sync + 'static {
    type Authorization: Send + 'static;
    type Attempt: AudioHandshakeAttempt;

    fn prepare_responder(
        &self,
        peer: AuthenticatedTransportPeer,
        initiator: &AudioSessionHello,
    ) -> impl Future<Output = Result<PreparedAudioResponder<Self::Attempt>, AudioHandshakeError>> + Send;

    fn prove_responder(
        &self,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
    ) -> impl Future<Output = Result<AudioSessionProof, AudioHandshakeError>> + Send;

    fn authorize_initiator(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
        proof: &AudioSessionProof,
    ) -> impl Future<Output = Result<Self::Authorization, AudioHandshakeError>> + Send;

    fn run_session(
        &self,
        session: LiveAudioSession<Self::Authorization>,
    ) -> impl Future<Output = Result<(), AudioHandshakeError>> + Send;
}

impl<S: LiveAudioResponderService> AudioSessionResponderAuth for S {
    type Authorization = S::Authorization;
    type Attempt = S::Attempt;

    async fn prepare_responder(
        &self,
        peer: AuthenticatedTransportPeer,
        initiator: &AudioSessionHello,
    ) -> Result<PreparedAudioResponder<Self::Attempt>, AudioHandshakeError> {
        LiveAudioResponderService::prepare_responder(self, peer, initiator).await
    }

    async fn prove_responder(
        &self,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
    ) -> Result<AudioSessionProof, AudioHandshakeError> {
        LiveAudioResponderService::prove_responder(self, transcript, exporter).await
    }

    async fn authorize_initiator(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
        proof: &AudioSessionProof,
    ) -> Result<Self::Authorization, AudioHandshakeError> {
        LiveAudioResponderService::authorize_initiator(self, peer, transcript, exporter, proof)
            .await
    }
}

pub struct LiveAudioProtocolHandler<S> {
    local_endpoint_id: IrohEndpointId,
    service: S,
    replay: AudioHandshakeReplayCache,
}

impl<S> fmt::Debug for LiveAudioProtocolHandler<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveAudioProtocolHandler")
            .field("local_endpoint_id", &self.local_endpoint_id)
            .finish_non_exhaustive()
    }
}

impl<S> LiveAudioProtocolHandler<S> {
    #[must_use]
    pub fn new(local_endpoint_id: IrohEndpointId, service: S) -> Self {
        Self {
            local_endpoint_id,
            service,
            replay: AudioHandshakeReplayCache::new(),
        }
    }
}

impl<S: LiveAudioResponderService> crate::HubProtocolHandler for LiveAudioProtocolHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let established = establish_responder(
            &connection,
            self.local_endpoint_id,
            &self.replay,
            &self.service,
        )
        .await
        .map_err(AcceptError::from_err)?;
        // BE-01: a share's frame streams only for an authenticated peer.
        connection.handshake_succeeded();
        self.service
            .run_session(LiveAudioSession::new(connection, established))
            .await
            .map_err(AcceptError::from_err)
    }
}

pub struct LiveAudioClient<A> {
    local_endpoint_id: IrohEndpointId,
    auth: Arc<A>,
    replay: AudioHandshakeReplayCache,
    dialer: HubDialer,
}

impl<A> fmt::Debug for LiveAudioClient<A> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveAudioClient")
            .field("local_endpoint_id", &self.local_endpoint_id)
            .finish_non_exhaustive()
    }
}

impl<A> LiveAudioClient<A> {
    #[must_use]
    pub fn new(local_endpoint_id: IrohEndpointId, auth: Arc<A>) -> Self {
        Self {
            local_endpoint_id,
            auth,
            replay: AudioHandshakeReplayCache::new(),
            dialer: HubDialer::new(HubProtocol::LiveAudio),
        }
    }
}

impl<A: AudioSessionInitiatorAuth> LiveAudioClient<A> {
    pub async fn connect(
        &self,
        endpoint: &Endpoint,
        destination: EndpointAddr,
        hello: AudioSessionHello,
    ) -> Result<LiveAudioSession<A::Authorization>, LiveAudioConnectError> {
        let reach = crate::resources::dial_deadline(&self.dialer.limits());
        self.connect_within(endpoint, destination, hello, reach)
            .await
    }

    /// [`Self::connect`], giving the peer `reach` to answer at all. The handshake that follows
    /// has its own deadlines, so a slow peer that did answer is not cut off.
    pub async fn connect_within(
        &self,
        endpoint: &Endpoint,
        destination: EndpointAddr,
        hello: AudioSessionHello,
        reach: std::time::Duration,
    ) -> Result<LiveAudioSession<A::Authorization>, LiveAudioConnectError> {
        let connection = tokio::time::timeout(reach, self.dialer.connect(endpoint, destination))
            .await
            .map_err(|_| crate::HubConnectError::Timeout)??;
        let established = establish_initiator(
            &connection,
            self.local_endpoint_id,
            hello,
            &self.replay,
            self.auth.as_ref(),
        )
        .await?;
        connection.handshake_succeeded();
        Ok(LiveAudioSession::new(connection, established))
    }
}

pub struct LiveAudioSession<A> {
    connection: HubConnection,
    control: Option<HubBiStream>,
    transcript: AudioSessionTranscript,
    authorization: A,
    /// Holds files to the call share of the relay budget while this call or
    /// voice session lives.
    _audio_budget: crate::RelayAudioSessionClaim,
}

impl<A> fmt::Debug for LiveAudioSession<A> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveAudioSession")
            .field("peer", &self.peer())
            .field("transcript", &self.transcript)
            .field("authorization", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl<A> LiveAudioSession<A> {
    fn new(connection: HubConnection, established: EstablishedAudioSession<A>) -> Self {
        Self {
            connection,
            control: Some(established.control),
            transcript: established.transcript,
            authorization: established.authorization,
            _audio_budget: crate::RelayBudget::global().enter_audio_session(),
        }
    }

    #[must_use]
    pub fn connection(&self) -> &HubConnection {
        &self.connection
    }

    #[must_use]
    pub fn peer(&self) -> AuthenticatedTransportPeer {
        AuthenticatedTransportPeer::from_connection(&self.connection)
    }

    #[must_use]
    pub const fn transcript(&self) -> &AudioSessionTranscript {
        &self.transcript
    }

    #[must_use]
    pub const fn authorization(&self) -> &A {
        &self.authorization
    }

    pub fn control_mut(&mut self) -> Option<&mut HubBiStream> {
        self.control.as_mut()
    }

    pub fn take_control(&mut self) -> Option<HubBiStream> {
        self.control.take()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LiveAudioConnectError {
    #[error(transparent)]
    Connect(#[from] crate::HubConnectError),
    #[error(transparent)]
    Handshake(#[from] AudioHandshakeError),
}
