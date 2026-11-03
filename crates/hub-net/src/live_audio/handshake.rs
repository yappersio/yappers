use std::{
    collections::BTreeMap,
    future::Future,
    sync::{Arc, Mutex},
};

use hub_core::{
    audio_session::{
        AudioSessionHello, AudioSessionHelloTranscript, AudioSessionProof, AudioSessionReady,
        AudioSessionRole, AudioSessionTranscript,
    },
    ids::{AccountId, AudioSessionId, IrohEndpointId},
    wire::{AudioSessionNonce, WireVersion},
};
use hub_crypto::{
    AUDIO_SESSION_EXPORTER_LABEL, AudioSessionExporterSecret, audio_session_exporter_context,
    bind_audio_session_exporter,
};
use tokio::time::timeout;

use crate::{
    AuthenticatedTransportPeer, HubBiStream, HubConnection, read_wire_body, write_wire_body,
};

const HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const REPLAY_CACHE_ENTRIES: usize = 4_096;
const PENDING_REPLAYS_PER_ENDPOINT: usize = 16;
const AUTHENTICATED_REPLAYS_PER_ACCOUNT: usize = 256;

pub trait AudioSessionResponderAuth: Send + Sync + 'static {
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
}

pub trait AudioSessionInitiatorAuth: Send + Sync + 'static {
    type Authorization: Send + 'static;
    type Attempt: AudioHandshakeAttempt;

    fn begin_initiator(
        &self,
        initiator: &AudioSessionHello,
    ) -> impl Future<Output = Result<Self::Attempt, AudioHandshakeError>> + Send;

    fn authorize_responder(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
        proof: &AudioSessionProof,
    ) -> impl Future<Output = Result<Self::Authorization, AudioHandshakeError>> + Send;

    fn prove_initiator(
        &self,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
    ) -> impl Future<Output = Result<AudioSessionProof, AudioHandshakeError>> + Send;
}

pub trait AudioHandshakeAttempt: Send {
    fn commit(&mut self, now_ms: u64) -> Result<(), AudioHandshakeError>;

    /// Last instant this hello can pass admission; guards are retained inclusively.
    fn replay_deadline_ms(&self) -> u64;
}

pub struct PreparedAudioResponder<T> {
    hello: AudioSessionHello,
    attempt: T,
}

impl<T> PreparedAudioResponder<T> {
    #[must_use]
    pub const fn new(hello: AudioSessionHello, attempt: T) -> Self {
        Self { hello, attempt }
    }

    pub fn into_parts(self) -> (AudioSessionHello, T) {
        (self.hello, self.attempt)
    }
}

#[derive(Clone, Debug)]
pub struct AudioHandshakeReplayCache {
    entries: Arc<Mutex<ReplayEntries>>,
}

type ReplayKey = (AudioSessionId, IrohEndpointId, AudioSessionNonce);

#[derive(Debug, Default)]
struct ReplayEntries {
    authenticated: BTreeMap<ReplayKey, (AccountId, u64)>,
    pending: BTreeMap<ReplayKey, u64>,
}

#[derive(Debug)]
struct ReplayReservation {
    cache: AudioHandshakeReplayCache,
    key: ReplayKey,
    account_id: AccountId,
    committed: bool,
}

impl AudioHandshakeReplayCache {
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: Arc::new(Mutex::new(ReplayEntries::default())),
        }
    }

    fn reserve(
        &self,
        hello: AudioSessionHello,
        endpoint_id: IrohEndpointId,
        now_ms: u64,
    ) -> Result<ReplayReservation, AudioHandshakeError> {
        let key = (
            hello.parameters.context.session_id,
            endpoint_id,
            hello.connection_nonce,
        );
        let account_id = if hello.role == AudioSessionRole::INITIATOR {
            hello.parameters.context.offerer.account_id
        } else {
            hello.parameters.context.answerer.account_id
        };
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| AudioHandshakeError::ReplayState)?;
        prune(&mut entries, now_ms);
        if entries.authenticated.contains_key(&key) || entries.pending.contains_key(&key) {
            return Err(AudioHandshakeError::Replay);
        }
        if entries.authenticated.len() + entries.pending.len() >= REPLAY_CACHE_ENTRIES
            || count_endpoint(&entries.pending, endpoint_id) >= PENDING_REPLAYS_PER_ENDPOINT
            || count_account(&entries.authenticated, account_id)
                >= AUTHENTICATED_REPLAYS_PER_ACCOUNT
        {
            return Err(AudioHandshakeError::ReplayState);
        }
        let timeout_ms =
            u64::try_from(HANDSHAKE_TIMEOUT.as_millis()).map_err(|_| AudioHandshakeError::Clock)?;
        let pending_expiry = now_ms
            .checked_add(timeout_ms)
            .ok_or(AudioHandshakeError::Clock)?
            .min(hello.parameters.absolute_deadline_ms);
        entries.pending.insert(key, pending_expiry);
        Ok(ReplayReservation {
            cache: self.clone(),
            key,
            account_id,
            committed: false,
        })
    }
}

impl Default for AudioHandshakeReplayCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplayReservation {
    fn commit(mut self, expiry_ms: u64, now_ms: u64) -> Result<(), AudioHandshakeError> {
        let mut entries = self
            .cache
            .entries
            .lock()
            .map_err(|_| AudioHandshakeError::ReplayState)?;
        prune(&mut entries, now_ms);
        if entries.pending.remove(&self.key).is_none()
            || expiry_ms <= now_ms
            || entries.authenticated.len() >= REPLAY_CACHE_ENTRIES
            || count_account(&entries.authenticated, self.account_id)
                >= AUTHENTICATED_REPLAYS_PER_ACCOUNT
        {
            return Err(AudioHandshakeError::ReplayState);
        }
        entries
            .authenticated
            .insert(self.key, (self.account_id, expiry_ms));
        self.committed = true;
        Ok(())
    }
}

impl Drop for ReplayReservation {
    fn drop(&mut self) {
        if !self.committed
            && let Ok(mut entries) = self.cache.entries.lock()
        {
            entries.pending.remove(&self.key);
        }
    }
}

fn prune(entries: &mut ReplayEntries, now_ms: u64) {
    entries
        .authenticated
        .retain(|_, (_, expiry)| *expiry >= now_ms);
    entries.pending.retain(|_, expiry| *expiry >= now_ms);
}

fn count_account(entries: &BTreeMap<ReplayKey, (AccountId, u64)>, account_id: AccountId) -> usize {
    entries
        .values()
        .filter(|(account, _)| *account == account_id)
        .count()
}

fn count_endpoint(entries: &BTreeMap<ReplayKey, u64>, endpoint_id: IrohEndpointId) -> usize {
    entries
        .keys()
        .filter(|(_, entry_endpoint, _)| *entry_endpoint == endpoint_id)
        .count()
}

pub(super) struct EstablishedAudioSession<A> {
    pub authorization: A,
    pub transcript: AudioSessionTranscript,
    pub control: HubBiStream,
}

pub(super) async fn establish_responder<A: AudioSessionResponderAuth>(
    connection: &HubConnection,
    local_endpoint_id: IrohEndpointId,
    replay: &AudioHandshakeReplayCache,
    auth: &A,
) -> Result<EstablishedAudioSession<A::Authorization>, AudioHandshakeError> {
    timeout(HANDSHAKE_TIMEOUT, async {
        let peer = AuthenticatedTransportPeer::from_connection(connection);
        let mut control = connection.accept_bi().await?;
        let initiator: AudioSessionHello =
            read_wire_body(control.recv_mut(), HANDSHAKE_TIMEOUT).await?;
        validate_hello(
            initiator.clone(),
            AudioSessionRole::INITIATOR,
            peer.endpoint_id(),
            local_endpoint_id,
        )?;
        let prepared = auth.prepare_responder(peer, &initiator).await?;
        let (responder, mut durable_attempt) = prepared.into_parts();
        validate_hello(
            responder.clone(),
            AudioSessionRole::RESPONDER,
            peer.endpoint_id(),
            local_endpoint_id,
        )?;
        let reservation = replay.reserve(initiator.clone(), peer.endpoint_id(), unix_time_ms()?)?;
        let (transcript, exporter) = bind_exporter(
            connection,
            AudioSessionHelloTranscript {
                version: WireVersion::new(),
                initiator_hello: initiator,
                responder_hello: responder.clone(),
            },
        )?;
        let responder_proof = auth.prove_responder(&transcript, &exporter).await?;
        validate_proof(&transcript, &responder_proof, AudioSessionRole::RESPONDER)?;
        write_wire_body(control.send_mut(), &responder, HANDSHAKE_TIMEOUT).await?;
        write_wire_body(control.send_mut(), &responder_proof, HANDSHAKE_TIMEOUT).await?;
        let initiator_proof = read_wire_body(control.recv_mut(), HANDSHAKE_TIMEOUT).await?;
        validate_proof(&transcript, &initiator_proof, AudioSessionRole::INITIATOR)?;
        let authorization = auth
            .authorize_initiator(peer, &transcript, &exporter, &initiator_proof)
            .await?;
        validate_deadline(transcript.hello_transcript.initiator_hello.parameters)?;
        let now_ms = unix_time_ms()?;
        reservation.commit(durable_attempt.replay_deadline_ms(), now_ms)?;
        durable_attempt.commit(now_ms)?;
        write_wire_body(
            control.send_mut(),
            &AudioSessionReady {
                ext: Default::default(),
                version: WireVersion::new(),
                transcript_id: transcript_id(transcript.clone())?,
            },
            HANDSHAKE_TIMEOUT,
        )
        .await?;
        Ok(EstablishedAudioSession {
            authorization,
            transcript,
            control,
        })
    })
    .await
    .map_err(|_| AudioHandshakeError::Timeout)?
}

pub(super) async fn establish_initiator<A: AudioSessionInitiatorAuth>(
    connection: &HubConnection,
    local_endpoint_id: IrohEndpointId,
    initiator: AudioSessionHello,
    replay: &AudioHandshakeReplayCache,
    auth: &A,
) -> Result<EstablishedAudioSession<A::Authorization>, AudioHandshakeError> {
    timeout(HANDSHAKE_TIMEOUT, async {
        let peer = AuthenticatedTransportPeer::from_connection(connection);
        validate_hello(
            initiator.clone(),
            AudioSessionRole::INITIATOR,
            local_endpoint_id,
            peer.endpoint_id(),
        )?;
        let mut durable_attempt = auth.begin_initiator(&initiator).await?;
        let mut control = connection.open_bi().await?;
        write_wire_body(control.send_mut(), &initiator, HANDSHAKE_TIMEOUT).await?;
        let responder: AudioSessionHello =
            read_wire_body(control.recv_mut(), HANDSHAKE_TIMEOUT).await?;
        validate_hello(
            responder.clone(),
            AudioSessionRole::RESPONDER,
            local_endpoint_id,
            peer.endpoint_id(),
        )?;
        let reservation = replay.reserve(responder.clone(), peer.endpoint_id(), unix_time_ms()?)?;
        let (transcript, exporter) = bind_exporter(
            connection,
            AudioSessionHelloTranscript {
                version: WireVersion::new(),
                initiator_hello: initiator,
                responder_hello: responder,
            },
        )?;
        let responder_proof = read_wire_body(control.recv_mut(), HANDSHAKE_TIMEOUT).await?;
        validate_proof(&transcript, &responder_proof, AudioSessionRole::RESPONDER)?;
        let authorization = auth
            .authorize_responder(peer, &transcript, &exporter, &responder_proof)
            .await?;
        let initiator_proof = auth.prove_initiator(&transcript, &exporter).await?;
        validate_proof(&transcript, &initiator_proof, AudioSessionRole::INITIATOR)?;
        write_wire_body(control.send_mut(), &initiator_proof, HANDSHAKE_TIMEOUT).await?;
        let ready: AudioSessionReady =
            read_wire_body(control.recv_mut(), HANDSHAKE_TIMEOUT).await?;
        ready
            .validate_exact(transcript_id(transcript.clone())?)
            .map_err(|_| AudioHandshakeError::InvalidReady)?;
        validate_deadline(transcript.hello_transcript.initiator_hello.parameters)?;
        let now_ms = unix_time_ms()?;
        reservation.commit(durable_attempt.replay_deadline_ms(), now_ms)?;
        durable_attempt.commit(now_ms)?;
        Ok(EstablishedAudioSession {
            authorization,
            transcript,
            control,
        })
    })
    .await
    .map_err(|_| AudioHandshakeError::Timeout)?
}

fn validate_hello(
    hello: AudioSessionHello,
    expected_role: AudioSessionRole,
    initiator_endpoint_id: IrohEndpointId,
    responder_endpoint_id: IrohEndpointId,
) -> Result<(), AudioHandshakeError> {
    hello
        .validate_shape()
        .map_err(|_| AudioHandshakeError::InvalidHello)?;
    if hello.role != expected_role
        || hello.parameters.offerer.endpoint_id != initiator_endpoint_id
        || hello.parameters.answerer.endpoint_id != responder_endpoint_id
    {
        return Err(AudioHandshakeError::EndpointOrRoleMismatch);
    }
    validate_deadline(hello.parameters)
}

fn validate_deadline(
    parameters: hub_core::audio_session::AudioSessionParameters,
) -> Result<(), AudioHandshakeError> {
    if parameters.absolute_deadline_ms <= unix_time_ms()? {
        return Err(AudioHandshakeError::Expired);
    }
    Ok(())
}

fn validate_proof(
    transcript: &AudioSessionTranscript,
    proof: &AudioSessionProof,
    expected_role: AudioSessionRole,
) -> Result<(), AudioHandshakeError> {
    proof
        .validate_shape()
        .map_err(|_| AudioHandshakeError::InvalidProof)?;
    if proof.unsigned.role != expected_role
        || proof.unsigned.transcript_id != transcript_id(transcript.clone())?
    {
        return Err(AudioHandshakeError::InvalidProof);
    }
    if expected_role == AudioSessionRole::INITIATOR {
        let secret = proof
            .unsigned
            .admission_secret
            .as_ref()
            .ok_or(AudioHandshakeError::InvalidProof)?;
        if hub_core::wire::derive_audio_admission_capability_id(secret)
            != transcript
                .hello_transcript
                .initiator_hello
                .parameters
                .admission_capability_id
        {
            return Err(AudioHandshakeError::InvalidProof);
        }
    } else if proof.unsigned.admission_secret.is_some() {
        return Err(AudioHandshakeError::InvalidProof);
    }
    Ok(())
}

fn bind_exporter(
    connection: &HubConnection,
    hello: AudioSessionHelloTranscript,
) -> Result<(AudioSessionTranscript, AudioSessionExporterSecret), AudioHandshakeError> {
    hello
        .validate_shape()
        .map_err(|_| AudioHandshakeError::InvalidTranscript)?;
    let context = audio_session_exporter_context(&hello)
        .map_err(|_| AudioHandshakeError::InvalidTranscript)?;
    let mut bytes = [0_u8; 32];
    connection
        .export_keying_material(&mut bytes, AUDIO_SESSION_EXPORTER_LABEL, &context)
        .map_err(|_| AudioHandshakeError::Exporter)?;
    let exporter = AudioSessionExporterSecret::try_from_bytes(bytes)
        .map_err(|_| AudioHandshakeError::Exporter)?;
    let transcript =
        bind_audio_session_exporter(hello, &exporter).map_err(|_| AudioHandshakeError::Exporter)?;
    Ok((transcript, exporter))
}

fn transcript_id(
    transcript: AudioSessionTranscript,
) -> Result<hub_core::wire::AudioSessionTranscriptId, AudioHandshakeError> {
    transcript
        .transcript_id()
        .map_err(|_| AudioHandshakeError::InvalidTranscript)
}

fn unix_time_ms() -> Result<u64, AudioHandshakeError> {
    hub_core::time::unix_now_ms().map_err(|_| AudioHandshakeError::Clock)
}

#[derive(Debug, thiserror::Error)]
pub enum AudioHandshakeError {
    #[error("live-audio hello is malformed")]
    InvalidHello,
    #[error("live-audio EndpointId or role is wrong")]
    EndpointOrRoleMismatch,
    #[error("live-audio deadline elapsed")]
    Expired,
    #[error("live-audio transcript is invalid")]
    InvalidTranscript,
    #[error("live-audio device or admission proof is invalid")]
    InvalidProof,
    #[error("live-audio ready frame is invalid")]
    InvalidReady,
    #[error("live-audio nonce was replayed")]
    Replay,
    #[error("live-audio replay cache is full or unavailable")]
    ReplayState,
    #[error("live-audio TLS exporter failed")]
    Exporter,
    #[error("live-audio handshake timed out")]
    Timeout,
    #[error("live-audio system clock is unavailable")]
    Clock,
    #[error("live-audio service rejected session: {0}")]
    Rejected(&'static str),
    #[error(transparent)]
    Frame(#[from] crate::FrameIoError),
    #[error(transparent)]
    Stream(#[from] crate::HubStreamError),
}

#[cfg(test)]
mod tests;
