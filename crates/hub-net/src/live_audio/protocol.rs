use std::{
    collections::HashMap,
    fmt,
    future::Future,
    sync::{Arc, Mutex, MutexGuard, OnceLock},
};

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

const MAX_SESSIONS_PER_ENDPOINT: usize = 2;
const MAX_SESSIONS_PROCESS: usize = 16;

static PROCESS_SESSION_COUNTS: OnceLock<Arc<Mutex<SessionCounts>>> = OnceLock::new();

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
    capacity: LiveAudioSessionCapacity,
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
            capacity: LiveAudioSessionCapacity::new(),
        }
    }

    #[must_use]
    pub fn with_capacity(mut self, capacity: LiveAudioSessionCapacity) -> Self {
        self.capacity = capacity;
        self
    }
}

impl<S: LiveAudioResponderService> crate::HubProtocolHandler for LiveAudioProtocolHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let permit = self
            .capacity
            .try_acquire(peer.endpoint_id())
            .map_err(AcceptError::from_err)?;
        let established = establish_responder(
            &connection,
            self.local_endpoint_id,
            &self.replay,
            &self.service,
        )
        .await
        .map_err(AcceptError::from_err)?;
        self.service
            .run_session(LiveAudioSession::new(connection, established, permit))
            .await
            .map_err(AcceptError::from_err)
    }
}

pub struct LiveAudioClient<A> {
    local_endpoint_id: IrohEndpointId,
    auth: Arc<A>,
    replay: AudioHandshakeReplayCache,
    dialer: HubDialer,
    capacity: LiveAudioSessionCapacity,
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
            capacity: LiveAudioSessionCapacity::new(),
        }
    }

    #[must_use]
    pub fn with_capacity(mut self, capacity: LiveAudioSessionCapacity) -> Self {
        self.capacity = capacity;
        self
    }
}

impl<A: AudioSessionInitiatorAuth> LiveAudioClient<A> {
    pub async fn connect(
        &self,
        endpoint: &Endpoint,
        destination: EndpointAddr,
        hello: AudioSessionHello,
    ) -> Result<LiveAudioSession<A::Authorization>, LiveAudioConnectError> {
        let permit = self
            .capacity
            .try_acquire(hello.parameters.answerer.endpoint_id)?;
        let connection = self.dialer.connect(endpoint, destination).await?;
        let established = establish_initiator(
            &connection,
            self.local_endpoint_id,
            hello,
            &self.replay,
            self.auth.as_ref(),
        )
        .await?;
        Ok(LiveAudioSession::new(connection, established, permit))
    }
}

pub struct LiveAudioSession<A> {
    connection: HubConnection,
    control: Option<HubBiStream>,
    transcript: AudioSessionTranscript,
    authorization: A,
    _permit: LiveAudioSessionPermit,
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
    fn new(
        connection: HubConnection,
        established: EstablishedAudioSession<A>,
        permit: LiveAudioSessionPermit,
    ) -> Self {
        Self {
            connection,
            control: Some(established.control),
            transcript: established.transcript,
            authorization: established.authorization,
            _permit: permit,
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

#[derive(Clone, Debug)]
pub struct LiveAudioSessionCapacity {
    inner: Arc<Mutex<SessionCounts>>,
}

#[derive(Debug, Default)]
struct SessionCounts {
    process: usize,
    by_endpoint: HashMap<IrohEndpointId, usize>,
}

impl LiveAudioSessionCapacity {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: PROCESS_SESSION_COUNTS
                .get_or_init(|| Arc::new(Mutex::new(SessionCounts::default())))
                .clone(),
        }
    }

    fn try_acquire(
        &self,
        endpoint_id: IrohEndpointId,
    ) -> Result<LiveAudioSessionPermit, LiveAudioSessionResourceError> {
        let mut counts = self.counts()?;
        if counts.process >= MAX_SESSIONS_PROCESS {
            return Err(LiveAudioSessionResourceError::ProcessLimit);
        }
        let endpoint_count = counts.by_endpoint.entry(endpoint_id).or_default();
        if *endpoint_count >= MAX_SESSIONS_PER_ENDPOINT {
            return Err(LiveAudioSessionResourceError::EndpointLimit);
        }
        *endpoint_count += 1;
        counts.process += 1;
        drop(counts);
        Ok(LiveAudioSessionPermit {
            capacity: self.clone(),
            endpoint_id,
        })
    }

    fn counts(&self) -> Result<MutexGuard<'_, SessionCounts>, LiveAudioSessionResourceError> {
        self.inner
            .lock()
            .map_err(|_| LiveAudioSessionResourceError::State)
    }
}

impl Default for LiveAudioSessionCapacity {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
struct LiveAudioSessionPermit {
    capacity: LiveAudioSessionCapacity,
    endpoint_id: IrohEndpointId,
}

impl Drop for LiveAudioSessionPermit {
    fn drop(&mut self) {
        if let Ok(mut counts) = self.capacity.counts() {
            let remove = counts
                .by_endpoint
                .get_mut(&self.endpoint_id)
                .is_some_and(|count| {
                    *count = count.saturating_sub(1);
                    *count == 0
                });
            if remove {
                counts.by_endpoint.remove(&self.endpoint_id);
            }
            counts.process = counts.process.saturating_sub(1);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LiveAudioSessionResourceError {
    #[error("live-audio process session limit reached")]
    ProcessLimit,
    #[error("live-audio endpoint session limit reached")]
    EndpointLimit,
    #[error("live-audio session resource state unavailable")]
    State,
}

#[derive(Debug, thiserror::Error)]
pub enum LiveAudioConnectError {
    #[error(transparent)]
    Resource(#[from] LiveAudioSessionResourceError),
    #[error(transparent)]
    Connect(#[from] crate::HubConnectError),
    #[error(transparent)]
    Handshake(#[from] AudioHandshakeError),
}
