use hub_core::audio_session::{AudioSessionHello, AudioSessionProof, AudioSessionTranscript};
use hub_crypto::AudioSessionExporterSecret;
use hub_net::{
    AuthenticatedTransportPeer,
    live_audio::{
        AudioHandshakeError, AudioSessionResponderAuth, LiveAudioResponderService,
        LiveAudioSession, PreparedAudioResponder,
    },
};
use tokio::sync::mpsc;

use super::{AudioSessionResponderAuthService, HubAudioAuthority, HubAudioHandshakeAttempt};

const INCOMING_AUDIO_SESSION_CAPACITY: usize = 4;

pub struct HubLiveAudioResponder {
    auth: AudioSessionResponderAuthService,
    sessions: mpsc::Sender<IncomingAudioSession>,
}

pub struct IncomingAudioSessions {
    sessions: mpsc::Receiver<IncomingAudioSession>,
}

pub struct IncomingAudioSession {
    session: LiveAudioSession<HubAudioAuthority>,
}

#[must_use]
pub fn incoming_audio_responder(
    auth: AudioSessionResponderAuthService,
) -> (HubLiveAudioResponder, IncomingAudioSessions) {
    let (sessions, receiver) = mpsc::channel(INCOMING_AUDIO_SESSION_CAPACITY);
    (
        HubLiveAudioResponder { auth, sessions },
        IncomingAudioSessions { sessions: receiver },
    )
}

impl IncomingAudioSessions {
    pub async fn recv(&mut self) -> Option<IncomingAudioSession> {
        self.sessions.recv().await
    }
}

impl IncomingAudioSession {
    #[must_use]
    pub fn session_id(&self) -> hub_core::ids::AudioSessionId {
        self.session
            .transcript()
            .hello_transcript
            .initiator_hello
            .parameters
            .context
            .session_id
    }

    pub fn into_session(self) -> LiveAudioSession<HubAudioAuthority> {
        self.session
    }
}

impl std::fmt::Debug for IncomingAudioSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IncomingAudioSession")
            .field("session_id", &self.session_id())
            .field("peer", &self.session.peer())
            .finish_non_exhaustive()
    }
}

impl LiveAudioResponderService for HubLiveAudioResponder {
    type Authorization = HubAudioAuthority;
    type Attempt = HubAudioHandshakeAttempt;

    async fn prepare_responder(
        &self,
        peer: AuthenticatedTransportPeer,
        initiator: &AudioSessionHello,
    ) -> Result<PreparedAudioResponder<Self::Attempt>, AudioHandshakeError> {
        self.auth.prepare_responder(peer, initiator).await
    }

    async fn prove_responder(
        &self,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
    ) -> Result<AudioSessionProof, AudioHandshakeError> {
        self.auth.prove_responder(transcript, exporter).await
    }

    async fn authorize_initiator(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
        proof: &AudioSessionProof,
    ) -> Result<Self::Authorization, AudioHandshakeError> {
        self.auth
            .authorize_initiator(peer, transcript, exporter, proof)
            .await
    }

    /// A DM call ring goes to this device's DM calls, which ring or answer
    /// busy (`crate::dm_call`); a durable DIRECT session to the queue.
    async fn run_session(
        &self,
        session: LiveAudioSession<Self::Authorization>,
    ) -> Result<(), AudioHandshakeError> {
        if session.authorization().is_ring() {
            crate::dm_call::ring_arrived(&self.auth.app, session);
            return Ok(());
        }
        self.sessions
            .try_send(IncomingAudioSession { session })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => {
                    AudioHandshakeError::Rejected("incoming audio session queue is full")
                }
                mpsc::error::TrySendError::Closed(_) => {
                    AudioHandshakeError::Rejected("incoming audio session receiver is unavailable")
                }
            })
    }
}
