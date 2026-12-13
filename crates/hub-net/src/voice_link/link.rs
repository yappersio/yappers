//! Opening one voice link with decision 19's handshake, and the open link:
//! its typed control stream, its media datagrams, (T13) its video frame
//! streams, and its path and statistics.

use std::{
    fmt,
    future::Future,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::{
    audio_media::{
        EncryptedMediaDatagram, EncryptedMediaDatagramError, SignedMediaKeyGrant,
        decode_encrypted_media_datagram, encode_encrypted_media_datagram,
    },
    codec::{
        CanonicalWireError, UnknownPart, WireBody, decode_canonical_body, encode_canonical_body,
    },
    ids::{AccountId, AudioSessionId, ManifestId, RoomChannelId, RoomId},
    limits::{VOICE_LINK_HEARTBEAT_INTERVAL_MS, VOICE_LINK_HEARTBEAT_TIMEOUT_MS},
    message::MessageType,
    soundboard::SoundboardPlay,
    video_media::StreamControl,
    voice_link::{
        ForwardControl, SignedVoiceLinkProof, VoiceLinkCloseReason, VoiceLinkFrame,
        VoiceLinkFrameKind, VoiceLinkHello, VoiceLinkReady, VoiceLinkReceiverReport, VoiceLinkRole,
        VoiceLinkShapeError, VoiceLinkTranscript, derive_voice_link_media_session_id,
        derive_voice_link_transcript_digest, derive_voice_link_video_session_id,
    },
    voice_state::VoiceJoinId,
    wire::{VoiceLinkNonce, VoiceLinkTranscriptDigest, WireVersion},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, OsEntropy,
    VOICE_LINK_EXPORTER_LABEL, VoiceLinkExporterSecret, sign_voice_link_proof,
    verify_voice_link_proof, voice_link_exporter_context,
};
use tokio::{
    io::AsyncWriteExt,
    sync::{Mutex as TokioMutex, watch},
    time::{MissedTickBehavior, interval, timeout, timeout_at},
};

use super::{
    InboundVoiceLink, VoiceLinkCapacity, VoiceLinkPermit,
    transport::{
        VoiceLinkDatagramError, VoiceLinkDialer, VoiceLinkFailure, VoiceLinkStats,
        VoiceLinkTransport, voice_queue_is_stale,
    },
    video::{
        CAMERA_STREAM_PRIORITY, SOUND_STREAM_PRIORITY, VIDEO_STREAM_PRIORITY, VideoSendStream,
    },
};
use crate::{
    AuthenticatedTransportPeer, GenericFrameIoError, HubTransportPath, IrohEndpointAddr,
    read_frame_generic,
    scoped_link::{ScopedLinkError, ScopedRecvStream, ScopedSendStream},
    write_frame_generic,
};

/// Bound on each read and write of the handshake.
pub const VOICE_LINK_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Lifetime of the hellos this module issues, inside the carrier's own
/// `VOICE_LINK_HELLO_TTL_MS` so a slow peer still finishes in time.
const HELLO_LIFETIME_MS: u64 = 20_000;
/// Bound on writing one control frame.
const CONTROL_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a side that wrote a close frame waits for the peer to close the
/// connection before closing it itself, so the frame arrives first.
const CLOSE_LINGER: Duration = Duration::from_secs(2);
/// How long a `BUSY` refusal asks the peer to wait: the longest the carrier
/// allows, since a full device frees a link only when a participant leaves.
const BUSY_RETRY_AFTER_MS: u32 = 5_000;
const HEARTBEAT_INTERVAL: Duration = Duration::from_millis(VOICE_LINK_HEARTBEAT_INTERVAL_MS);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_millis(VOICE_LINK_HEARTBEAT_TIMEOUT_MS);
const CLOSE_LABEL: &[u8] = b"voice link closed";

/// The local participation a link joins: the voice channel this device is
/// in, its account and current manifest, its join id and its device keys.
#[derive(Clone)]
pub struct VoiceLinkParticipant {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub join_id: VoiceJoinId,
    pub device: Arc<DeviceKeyBundle>,
}

impl VoiceLinkParticipant {
    fn hello(&self, now_ms: u64) -> Result<VoiceLinkHello, VoiceLinkError> {
        let mut nonce = [0_u8; 32];
        OsEntropy.fill(&mut nonce)?;
        Ok(VoiceLinkHello {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: self.room_id,
            channel_id: self.channel_id,
            account_id: self.account_id,
            device_id: self.device.device_id(),
            device_generation: self.device.generation(),
            manifest_id: self.manifest_id,
            device_signing_public_key: self.device.signing_key().public_key(),
            join_id: self.join_id,
            nonce: VoiceLinkNonce::from_bytes(nonce),
            issued_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(HELLO_LIFETIME_MS),
        })
    }
}

/// What the application decides during a handshake (V5b): which local
/// participation an inbound link joins, and whether the peer may link.
pub trait VoiceLinkAuthority: Send + Sync {
    /// The caller's clock, in Unix milliseconds: hellos are issued at it and
    /// the peer's hello must be current at it.
    fn now_ms(&self) -> u64;

    /// The local participation `initiator` asks to link to, or the reason to
    /// refuse, typically `UNAUTHORIZED` when this device is in no voice
    /// channel. A participation in another room or channel than the hello
    /// names is refused `UNAUTHORIZED` by the handshake itself.
    fn local_participant(
        &self,
        initiator: &VoiceLinkHello,
    ) -> impl Future<Output = Result<VoiceLinkParticipant, VoiceLinkCloseReason>> + Send;

    /// Admits the peer whose proof has verified against the signing key its
    /// own hello names: that key must be the named device's in the peer
    /// account's current manifest, `peer` must be that device's endpoint,
    /// the peer's join id must be its current presence in the channel, it
    /// must hold voice standing there (decision 43), and no block may stand
    /// between the accounts. Otherwise the reason to refuse.
    fn admit_peer(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &VoiceLinkTranscript,
        local_role: VoiceLinkRole,
    ) -> impl Future<Output = Result<(), VoiceLinkCloseReason>> + Send;
}

#[derive(Debug, thiserror::Error)]
pub enum VoiceLinkError {
    #[error(transparent)]
    Link(#[from] ScopedLinkError),
    #[error(transparent)]
    Frame(#[from] GenericFrameIoError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Shape(#[from] VoiceLinkShapeError),
    #[error(transparent)]
    Datagram(#[from] VoiceLinkDatagramError),
    #[error(transparent)]
    MediaDatagram(#[from] EncryptedMediaDatagramError),
    /// This device already holds [`super::MAX_VOICE_LINKS`] links, so it
    /// dialed nothing.
    #[error("this device already holds its most voice links")]
    CapacityReached,
    /// This side refused the link, and told the peer why.
    #[error("voice link refused with {reason:?}: {detail}")]
    Refused {
        reason: VoiceLinkCloseReason,
        detail: &'static str,
    },
    /// The peer closed the link, or refused to open it, with a close frame.
    #[error("voice link peer closed with {reason:?} (retry_after_ms {retry_after_ms:?})")]
    ClosedByPeer {
        reason: VoiceLinkCloseReason,
        retry_after_ms: Option<u32>,
    },
    #[error("voice link peer sent nothing for three heartbeat intervals")]
    HeartbeatTimeout,
    /// The peer sent a control frame whose tag this build does not know;
    /// [`VoiceLink::recv_control`] answers it `Unsupported` and reads on.
    #[error("voice link peer sent a control frame of unknown tag {tag}")]
    UnknownControl { tag: u16 },
    /// The peer sent a control frame of a tag this build knows holding a
    /// part it does not -- a critical field, a nested kind such as a newer
    /// screen-share control; [`VoiceLink::recv_control`] skips it and reads
    /// on.
    #[error("voice link peer sent a control frame holding {part:?}, unknown to this build")]
    UnsupportedControl { part: UnknownPart },
}

fn refused(reason: VoiceLinkCloseReason, detail: &'static str) -> VoiceLinkError {
    VoiceLinkError::Refused { reason, detail }
}

/// What became of one media frame handed to [`VoiceLink::send_media`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaSend {
    /// It left on the connection.
    Sent,
    /// It was dropped: more than 100 ms of datagrams of its size already
    /// waited on the connection, so it would have arrived too late to play.
    SkippedStale,
}

/// Dials `remote` and opens a voice link to it as the initiator, unless this
/// device already holds [`super::MAX_VOICE_LINKS`] links.
pub async fn dial_voice_link<A: VoiceLinkAuthority>(
    dialer: &dyn VoiceLinkDialer,
    remote: IrohEndpointAddr,
    capacity: &VoiceLinkCapacity,
    participant: &VoiceLinkParticipant,
    authority: &A,
) -> Result<VoiceLink, VoiceLinkError> {
    let permit = capacity
        .try_acquire()
        .ok_or(VoiceLinkError::CapacityReached)?;
    let transport = dialer.dial(remote).await?;
    let (mut send, mut recv) = match transport.open_bi().await {
        Ok(streams) => streams,
        Err(error) => {
            let error = closed_busy(&*transport).await.unwrap_or(error.into());
            transport.close(u32::from(VoiceLinkCloseReason::DONE.code()), CLOSE_LABEL);
            return Err(error);
        }
    };
    match initiate(&*transport, &mut send, &mut recv, participant, authority).await {
        Ok((transcript, digest)) => Ok(VoiceLink::new(
            transport,
            VoiceLinkRole::INITIATOR,
            transcript,
            digest,
            (send, recv),
            permit,
        )),
        Err(error) => {
            let error = closed_busy(&*transport).await.unwrap_or(error);
            Err(abort(&*transport, &mut send, error).await)
        }
    }
}

/// BE-01: a responder at its link cap closes the connection `BUSY` before it
/// takes any stream. The initiator reads that close as the refusal it is,
/// with the retry hint the close frame of a later refusal carries.
async fn closed_busy(transport: &dyn VoiceLinkTransport) -> Option<VoiceLinkError> {
    let closed = timeout(Duration::ZERO, transport.closed()).await.ok()?;
    (closed.code == u32::from(VoiceLinkCloseReason::BUSY.code())).then_some(
        VoiceLinkError::ClosedByPeer {
            reason: VoiceLinkCloseReason::BUSY,
            retry_after_ms: Some(BUSY_RETRY_AFTER_MS),
        },
    )
}

/// Opens an inbound voice link its device admitted, as the responder, by the
/// link's deadline ([`InboundVoiceLink::deadline`]): waiting for its stream
/// and the whole handshake count against it, and a link that misses it is
/// closed `TIMEOUT`. Only an authorized peer takes a place among the
/// device's [`super::MAX_VOICE_LINKS`] links; beyond them it is answered
/// `BUSY` with a retry hint.
pub async fn accept_voice_link<A: VoiceLinkAuthority>(
    mut inbound: InboundVoiceLink,
    authority: &A,
) -> Result<VoiceLink, VoiceLinkError> {
    let transport = inbound.transport();
    let deadline = inbound.deadline();
    let (mut send, mut recv) = match timeout_at(deadline, transport.accept_bi()).await {
        Ok(streams) => streams?,
        Err(_) => {
            let reason = VoiceLinkCloseReason::TIMEOUT;
            transport.close(u32::from(reason.code()), CLOSE_LABEL);
            return Err(GenericFrameIoError::ReadTimeout.into());
        }
    };
    let responded = timeout_at(
        deadline,
        respond(
            &*transport,
            &mut send,
            &mut recv,
            inbound.capacity(),
            authority,
        ),
    )
    .await
    .unwrap_or_else(|_| Err(GenericFrameIoError::ReadTimeout.into()));
    match responded {
        Ok((transcript, digest, permit)) => {
            inbound.established();
            Ok(VoiceLink::new(
                transport,
                VoiceLinkRole::RESPONDER,
                transcript,
                digest,
                (send, recv),
                permit,
            ))
        }
        Err(error) => Err(abort(&*transport, &mut send, error).await),
    }
}

async fn initiate<A: VoiceLinkAuthority>(
    transport: &dyn VoiceLinkTransport,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    participant: &VoiceLinkParticipant,
    authority: &A,
) -> Result<(VoiceLinkTranscript, VoiceLinkTranscriptDigest), VoiceLinkError> {
    let now_ms = authority.now_ms();
    let hello = participant.hello(now_ms)?;
    write_message(send, &hello, VOICE_LINK_HANDSHAKE_TIMEOUT).await?;
    let responder: VoiceLinkHello =
        read_message(recv, transport, VOICE_LINK_HANDSHAKE_TIMEOUT).await?;
    let transcript = VoiceLinkTranscript {
        version: WireVersion::new(),
        initiator: hello,
        responder,
    };
    let digest = check_transcript(&transcript, VoiceLinkRole::RESPONDER, now_ms)?;
    let exporter = exporter_secret(transport, &transcript)?;
    let proof = sign_voice_link_proof(
        &participant.device,
        &transcript,
        VoiceLinkRole::INITIATOR,
        &exporter,
    )?;
    write_message(send, &proof, VOICE_LINK_HANDSHAKE_TIMEOUT).await?;
    let responder_proof: SignedVoiceLinkProof =
        read_message(recv, transport, VOICE_LINK_HANDSHAKE_TIMEOUT).await?;
    verify_voice_link_proof(
        &transcript,
        VoiceLinkRole::RESPONDER,
        &exporter,
        transcript.responder.device_signing_public_key,
        &responder_proof,
    )
    .map_err(|_| {
        refused(
            VoiceLinkCloseReason::UNAUTHORIZED,
            "the responder's proof does not verify",
        )
    })?;
    authority
        .admit_peer(transport.remote(), &transcript, VoiceLinkRole::INITIATOR)
        .await
        .map_err(|reason| refused(reason, "the responder may not link"))?;
    let ready: VoiceLinkReady = read_message(recv, transport, VOICE_LINK_HANDSHAKE_TIMEOUT).await?;
    if ready.transcript_digest != digest {
        return Err(refused(
            VoiceLinkCloseReason::PROTOCOL,
            "the responder's ready names another transcript",
        ));
    }
    Ok((transcript, digest))
}

/// The responder's handshake. The authorized peer's link takes its place in
/// `capacity` before the responder's proof goes out.
async fn respond<A: VoiceLinkAuthority>(
    transport: &dyn VoiceLinkTransport,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    capacity: &VoiceLinkCapacity,
    authority: &A,
) -> Result<
    (
        VoiceLinkTranscript,
        VoiceLinkTranscriptDigest,
        VoiceLinkPermit,
    ),
    VoiceLinkError,
> {
    let now_ms = authority.now_ms();
    let initiator: VoiceLinkHello =
        read_message(recv, transport, VOICE_LINK_HANDSHAKE_TIMEOUT).await?;
    let participant = authority
        .local_participant(&initiator)
        .await
        .map_err(|reason| refused(reason, "no local participation to link the initiator to"))?;
    let hello = participant.hello(now_ms)?;
    let transcript = VoiceLinkTranscript {
        version: WireVersion::new(),
        initiator,
        responder: hello,
    };
    let digest = check_transcript(&transcript, VoiceLinkRole::INITIATOR, now_ms)?;
    write_message(send, &transcript.responder, VOICE_LINK_HANDSHAKE_TIMEOUT).await?;
    let exporter = exporter_secret(transport, &transcript)?;
    let initiator_proof: SignedVoiceLinkProof =
        read_message(recv, transport, VOICE_LINK_HANDSHAKE_TIMEOUT).await?;
    verify_voice_link_proof(
        &transcript,
        VoiceLinkRole::INITIATOR,
        &exporter,
        transcript.initiator.device_signing_public_key,
        &initiator_proof,
    )
    .map_err(|_| {
        refused(
            VoiceLinkCloseReason::UNAUTHORIZED,
            "the initiator's proof does not verify",
        )
    })?;
    authority
        .admit_peer(transport.remote(), &transcript, VoiceLinkRole::RESPONDER)
        .await
        .map_err(|reason| refused(reason, "the initiator may not link"))?;
    let permit = capacity.try_acquire().ok_or_else(|| {
        refused(
            VoiceLinkCloseReason::BUSY,
            "this device holds its most voice links",
        )
    })?;
    let proof = sign_voice_link_proof(
        &participant.device,
        &transcript,
        VoiceLinkRole::RESPONDER,
        &exporter,
    )?;
    write_message(send, &proof, VOICE_LINK_HANDSHAKE_TIMEOUT).await?;
    let ready = VoiceLinkReady {
        ext: Default::default(),
        version: WireVersion::new(),
        transcript_digest: digest,
    };
    write_message(send, &ready, VOICE_LINK_HANDSHAKE_TIMEOUT).await?;
    Ok((transcript, digest, permit))
}

/// Both hellos must name one room and one voice channel -- a peer in another
/// is refused `UNAUTHORIZED` -- and the peer's hello must be current.
fn check_transcript(
    transcript: &VoiceLinkTranscript,
    peer: VoiceLinkRole,
    now_ms: u64,
) -> Result<VoiceLinkTranscriptDigest, VoiceLinkError> {
    match transcript.validate_shape() {
        Ok(()) => {}
        Err(VoiceLinkShapeError::RoomMismatch | VoiceLinkShapeError::ChannelMismatch) => {
            return Err(refused(
                VoiceLinkCloseReason::UNAUTHORIZED,
                "the peer is in another voice channel",
            ));
        }
        Err(_) => {
            return Err(refused(
                VoiceLinkCloseReason::PROTOCOL,
                "invalid voice link transcript",
            ));
        }
    }
    if !transcript.hello(peer).is_current_at(now_ms) {
        return Err(refused(
            VoiceLinkCloseReason::PROTOCOL,
            "the peer's hello is not current",
        ));
    }
    Ok(derive_voice_link_transcript_digest(transcript)?)
}

fn exporter_secret(
    transport: &dyn VoiceLinkTransport,
    transcript: &VoiceLinkTranscript,
) -> Result<VoiceLinkExporterSecret, VoiceLinkError> {
    let context = voice_link_exporter_context(transcript)?;
    let secret = transport.export_secret(VOICE_LINK_EXPORTER_LABEL, &context)?;
    Ok(VoiceLinkExporterSecret::try_from_bytes(secret)?)
}

async fn write_message<T: WireBody>(
    send: &mut ScopedSendStream,
    value: &T,
    deadline: Duration,
) -> Result<(), VoiceLinkError> {
    let body = encode_canonical_body(value)?;
    write_frame_generic(send, T::MESSAGE_TYPE, &body, deadline).await?;
    Ok(())
}

/// Reads one message of type `T`. A close frame in its place becomes
/// [`VoiceLinkError::ClosedByPeer`]; anything else is a version or protocol
/// refusal.
async fn read_message<T: WireBody>(
    recv: &mut ScopedRecvStream,
    transport: &dyn VoiceLinkTransport,
    deadline: Duration,
) -> Result<T, VoiceLinkError> {
    let frame = tokio::select! {
        biased;
        frame = read_frame_generic(recv, &[MessageType::LiveAudio], deadline) => frame?,
        closed = transport.closed() => {
            return Err(ScopedLinkError::Closed { code: closed.code }.into());
        }
    };
    let body = frame.body();
    if let Ok(value) = decode_canonical_body::<T>(body) {
        return Ok(value);
    }
    match decode_canonical_body::<VoiceLinkFrame>(body) {
        Ok(VoiceLinkFrame {
            kind:
                VoiceLinkFrameKind::Close {
                    reason,
                    retry_after_ms,
                },
            ..
        }) => Err(VoiceLinkError::ClosedByPeer {
            reason: reason.effective(),
            retry_after_ms,
        }),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(tag)))
            if frame_tag(body) == Some(tag) =>
        {
            Err(VoiceLinkError::UnknownControl { tag })
        }
        Err(CanonicalWireError::Unknown(part)) => Err(VoiceLinkError::UnsupportedControl { part }),
        _ if leading_version_differs(body) => Err(refused(
            VoiceLinkCloseReason::VERSION,
            "the peer speaks another wire version",
        )),
        _ => Err(refused(
            VoiceLinkCloseReason::PROTOCOL,
            "the peer sent an unexpected voice link message",
        )),
    }
}

/// The tag of the voice link frame `body` holds, read past its version: an
/// unknown kind of that tag is the frame's own, any other a part inside it.
fn frame_tag(body: &[u8]) -> Option<u16> {
    postcard::take_from_bytes::<(u16, u16)>(body)
        .ok()
        .map(|((_, tag), _)| tag)
}

fn leading_version_differs(body: &[u8]) -> bool {
    matches!(
        postcard::take_from_bytes::<u16>(body),
        Ok((code, _)) if code != WireVersion::new().code()
    )
}

/// Best effort: the close frame for `reason`, carrying the retry hint when
/// it is `BUSY`.
async fn write_close(send: &mut ScopedSendStream, reason: VoiceLinkCloseReason) {
    let frame = VoiceLinkFrame {
        version: WireVersion::new(),
        kind: VoiceLinkFrameKind::Close {
            reason,
            retry_after_ms: (reason == VoiceLinkCloseReason::BUSY).then_some(BUSY_RETRY_AFTER_MS),
        },
    };
    let _ = write_message(send, &frame, CONTROL_WRITE_TIMEOUT).await;
}

/// Finishes the control stream and closes the connection with `reason`,
/// after waiting up to [`CLOSE_LINGER`] for the peer to close first when
/// this side just wrote a close frame.
async fn finish(
    transport: &dyn VoiceLinkTransport,
    send: &mut ScopedSendStream,
    reason: VoiceLinkCloseReason,
    linger: bool,
) {
    let _ = timeout(CONTROL_WRITE_TIMEOUT, send.shutdown()).await;
    if linger {
        let _ = timeout(CLOSE_LINGER, transport.closed()).await;
    }
    transport.close(u32::from(reason.code()), CLOSE_LABEL);
}

/// Ends a handshake that failed with `error`: a refusal tells the peer why
/// in a close frame; every failure closes the connection. Returns `error`.
async fn abort(
    transport: &dyn VoiceLinkTransport,
    send: &mut ScopedSendStream,
    error: VoiceLinkError,
) -> VoiceLinkError {
    let (reason, wrote_close) = match &error {
        VoiceLinkError::Refused { reason, .. } => {
            write_close(send, *reason).await;
            (*reason, true)
        }
        VoiceLinkError::ClosedByPeer { reason, .. } => (*reason, false),
        VoiceLinkError::Frame(
            GenericFrameIoError::ReadTimeout | GenericFrameIoError::WriteTimeout,
        ) => (VoiceLinkCloseReason::TIMEOUT, false),
        _ => (VoiceLinkCloseReason::PROTOCOL, false),
    };
    finish(transport, send, reason, wrote_close).await;
    error
}

/// One control message a peer sent on an open link, after its close, which
/// ends the link and arrives as [`VoiceLinkError::ClosedByPeer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceLinkControl {
    /// The peer's media key for its direction, checked to key exactly that
    /// direction of this link; its signature and lifetime are checked when
    /// it is opened.
    MediaKeyGrant(SignedMediaKeyGrant),
    ReceiverReport(VoiceLinkReceiverReport),
    Heartbeat,
    /// T13: one screen-share control.
    Stream(StreamControl),
    /// The peer's link-level video key for its direction, checked to key
    /// exactly that direction of this link's video session.
    VideoKey(SignedMediaKeyGrant),
    /// P-VOICE-FORWARDERS: one forward attachment control.
    Forward(ForwardControl),
    /// Soundboard: one sender-signed soundboard play.
    Soundboard(SoundboardPlay),
    /// P-FORWARD-COMPAT D6: the peer does not know a control this side sent,
    /// of tag `tag`.
    Unsupported {
        tag: u16,
    },
}

struct ControlReader {
    recv: ScopedRecvStream,
    last_heartbeat: u64,
    last_report: u64,
}

/// One open voice link. Its control stream carries typed frames in both
/// directions; its datagrams carry the link's encrypted media frames over
/// whatever path the connection has; (T13) its unidirectional streams carry
/// a screen share's video frames, one each. Dropping the link closes it.
pub struct VoiceLink {
    pub(super) transport: Arc<dyn VoiceLinkTransport>,
    role: VoiceLinkRole,
    transcript: VoiceLinkTranscript,
    media_session_id: AudioSessionId,
    video_session_id: AudioSessionId,
    send: TokioMutex<ScopedSendStream>,
    control: TokioMutex<ControlReader>,
    next_heartbeat: AtomicU64,
    last_rtt_us: AtomicU64,
    failure: OnceLock<VoiceLinkFailure>,
    /// Note 33, S7r2: the unidirectional streams, routed by type.
    pub(super) uni: super::app_stream::UniStreams,
    _permit: VoiceLinkPermit,
}

impl fmt::Debug for VoiceLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VoiceLink")
            .field("role", &self.role)
            .field("transcript", &self.transcript)
            .field("media_session_id", &self.media_session_id)
            .finish_non_exhaustive()
    }
}

fn rtt_us(rtt: Duration) -> u64 {
    u64::try_from(rtt.as_micros()).unwrap_or(u64::MAX).max(1)
}

impl VoiceLink {
    fn new(
        transport: Arc<dyn VoiceLinkTransport>,
        role: VoiceLinkRole,
        transcript: VoiceLinkTranscript,
        digest: VoiceLinkTranscriptDigest,
        (send, recv): (ScopedSendStream, ScopedRecvStream),
        permit: VoiceLinkPermit,
    ) -> Self {
        transport.opened();
        let rtt = transport.stats().rtt;
        Self {
            transport,
            role,
            transcript,
            media_session_id: derive_voice_link_media_session_id(&digest),
            video_session_id: derive_voice_link_video_session_id(&digest),
            send: TokioMutex::new(send),
            control: TokioMutex::new(ControlReader {
                recv,
                last_heartbeat: 0,
                last_report: 0,
            }),
            next_heartbeat: AtomicU64::new(1),
            last_rtt_us: AtomicU64::new(rtt.map_or(0, rtt_us)),
            failure: OnceLock::new(),
            uni: super::app_stream::UniStreams::default(),
            _permit: permit,
        }
    }

    #[must_use]
    pub const fn local_role(&self) -> VoiceLinkRole {
        self.role
    }

    #[must_use]
    pub const fn transcript(&self) -> &VoiceLinkTranscript {
        &self.transcript
    }

    #[must_use]
    pub fn local_hello(&self) -> &VoiceLinkHello {
        self.transcript.hello(self.role)
    }

    #[must_use]
    pub fn peer_hello(&self) -> &VoiceLinkHello {
        self.transcript.hello(self.role.peer())
    }

    /// The session id of both directions' media key grants and of every
    /// media frame on this link.
    #[must_use]
    pub const fn media_session_id(&self) -> AudioSessionId {
        self.media_session_id
    }

    /// T13: the session id of both directions' video key grants and of
    /// every video frame on this link.
    #[must_use]
    pub const fn video_session_id(&self) -> AudioSessionId {
        self.video_session_id
    }

    #[must_use]
    pub fn peer(&self) -> AuthenticatedTransportPeer {
        self.transport.remote()
    }

    /// T13: the connection's path and QUIC statistics, read now.
    #[must_use]
    pub fn stats(&self) -> VoiceLinkStats {
        let stats = self.transport.stats();
        if let Some(rtt) = stats.rtt {
            self.last_rtt_us.store(rtt_us(rtt), Ordering::Relaxed);
        }
        stats
    }

    /// A failed connection may have no selected path left at teardown.
    pub fn last_rtt(&self) -> Option<Duration> {
        let us = self.last_rtt_us.load(Ordering::Relaxed);
        (us != 0).then(|| Duration::from_micros(us))
    }

    /// Called on the link I/O tasks, before reporting a failure to the mixer.
    pub fn note_failure(&self, error: &VoiceLinkError) {
        self.failure.get_or_init(|| match error {
            VoiceLinkError::ClosedByPeer { reason, .. } => {
                VoiceLinkFailure::peer(u64::from(reason.code()))
            }
            VoiceLinkError::Refused { reason, .. } => VoiceLinkFailure::Refused(*reason),
            VoiceLinkError::HeartbeatTimeout
            | VoiceLinkError::Frame(GenericFrameIoError::ReadTimeout) => {
                VoiceLinkFailure::HeartbeatTimeout
            }
            VoiceLinkError::Frame(GenericFrameIoError::WriteTimeout) => {
                VoiceLinkFailure::ControlWriteTimeout
            }
            VoiceLinkError::Link(_)
            | VoiceLinkError::Frame(GenericFrameIoError::Io(_))
            | VoiceLinkError::Datagram(VoiceLinkDatagramError::Closed) => self
                .transport
                .close_cause()
                .unwrap_or(VoiceLinkFailure::TransportIo),
            _ => VoiceLinkFailure::Protocol,
        });
    }

    pub fn failure(&self) -> Option<VoiceLinkFailure> {
        self.failure.get().copied()
    }

    /// A synchronous datagram send can fail before the readers observe
    /// shutdown. Consult the transport on the manager task in that case.
    pub fn end_cause(&self) -> Option<VoiceLinkFailure> {
        self.failure().or_else(|| self.transport.close_cause())
    }

    /// T13: opens the stream one video frame goes out on
    /// (`super::write_video_frame`). Waits while the peer holds as many of
    /// this side's streams open as it allows.
    pub async fn open_video_stream(&self) -> Result<VideoSendStream, VoiceLinkError> {
        Ok(self.transport.open_uni(VIDEO_STREAM_PRIORITY).await?)
    }

    /// Opens the stream one camera frame goes out on, as
    /// [`Self::open_video_stream`] does, but written ahead of any screen
    /// video.
    pub async fn open_camera_stream(&self) -> Result<VideoSendStream, VoiceLinkError> {
        Ok(self.transport.open_uni(CAMERA_STREAM_PRIORITY).await?)
    }

    /// T13: opens the stream one frame of a share's sound goes out on, as
    /// [`Self::open_video_stream`] does, but written ahead of any video.
    pub async fn open_sound_stream(&self) -> Result<VideoSendStream, VoiceLinkError> {
        Ok(self.transport.open_uni(SOUND_STREAM_PRIORITY).await?)
    }

    /// T13: the next stream the peer sent one video frame on
    /// (`super::read_video_frame`).
    pub async fn accept_video_stream(&self) -> Result<ScopedRecvStream, VoiceLinkError> {
        self.uni
            .accept(&*self.transport, super::app_stream::UniKind::Frame)
            .await
    }

    /// The connection's current path.
    #[must_use]
    pub fn path(&self) -> HubTransportPath {
        *self.transport.path().borrow()
    }

    /// Follows the connection's path as it changes.
    #[must_use]
    pub fn path_changes(&self) -> watch::Receiver<HubTransportPath> {
        self.transport.path()
    }

    /// Sends one encrypted media frame to the peer as a datagram, over
    /// whatever path the connection currently has, direct or relayed. The
    /// datagram is scoped to this link: the seal's associated data names its
    /// session, sender and receiver. A frame is skipped when more than
    /// [`super::MAX_QUEUED_VOICE_DATAGRAMS`] of its own size already wait on
    /// the connection: it would arrive after the jitter buffer gave up on it.
    pub fn send_media(&self, frame: &EncryptedMediaDatagram) -> Result<MediaSend, VoiceLinkError> {
        let datagram = encode_encrypted_media_datagram(frame)?;
        if voice_queue_is_stale(self.transport.datagram_queued_bytes(), datagram.len()) {
            return Ok(MediaSend::SkippedStale);
        }
        self.transport.send_datagram(datagram)?;
        Ok(MediaSend::Sent)
    }

    /// The next encrypted media frame the peer sent this device on this
    /// link. A datagram that is not one is dropped, as unreliable media may
    /// be.
    pub async fn recv_media(&self) -> Result<EncryptedMediaDatagram, VoiceLinkError> {
        loop {
            let datagram = self.transport.read_datagram().await?;
            if let Ok(frame) = decode_encrypted_media_datagram(&datagram) {
                return Ok(frame);
            }
        }
    }

    /// Sends this side's media key for its direction of the link: at open
    /// and at every rotation. The grant must key exactly that direction.
    pub async fn send_media_key_grant(
        &self,
        grant: SignedMediaKeyGrant,
    ) -> Result<(), VoiceLinkError> {
        self.transcript
            .check_media_key_grant(self.media_session_id, self.role, &grant)?;
        self.send_frame(VoiceLinkFrameKind::MediaKeyGrant(grant))
            .await
    }

    /// T13: sends one screen-share control.
    pub async fn send_stream_control(&self, control: StreamControl) -> Result<(), VoiceLinkError> {
        self.send_frame(VoiceLinkFrameKind::Stream(control)).await
    }

    /// Sends this side's link-level video key for its direction of the link,
    /// at open and at every rotation; it keys every video lane this device
    /// sends on the link. The grant must key exactly that direction.
    pub async fn send_video_key(&self, grant: SignedMediaKeyGrant) -> Result<(), VoiceLinkError> {
        self.transcript
            .check_media_key_grant(self.video_session_id, self.role, &grant)?;
        self.send_frame(VoiceLinkFrameKind::VideoKey(grant)).await
    }

    /// P-VOICE-FORWARDERS: sends one forward attachment control.
    pub async fn send_forward_control(
        &self,
        control: ForwardControl,
    ) -> Result<(), VoiceLinkError> {
        self.send_frame(VoiceLinkFrameKind::Forward(control)).await
    }

    /// Sends one sender-signed soundboard play. A hop verifies its origin
    /// signature; this link carries it unchanged.
    pub async fn send_soundboard(&self, play: SoundboardPlay) -> Result<(), VoiceLinkError> {
        self.send_frame(VoiceLinkFrameKind::Soundboard(play)).await
    }

    /// Sends this side's report on the media it received.
    pub async fn send_receiver_report(
        &self,
        report: VoiceLinkReceiverReport,
    ) -> Result<(), VoiceLinkError> {
        self.send_frame(VoiceLinkFrameKind::ReceiverReport(report))
            .await
    }

    /// Sends the next heartbeat.
    pub async fn send_heartbeat(&self) -> Result<(), VoiceLinkError> {
        let sequence = self.next_heartbeat.fetch_add(1, Ordering::Relaxed);
        self.send_frame(VoiceLinkFrameKind::Heartbeat { sequence })
            .await
    }

    /// Sends a heartbeat every [`VOICE_LINK_HEARTBEAT_INTERVAL_MS`], the
    /// first at once, until one fails; returns that failure.
    pub async fn run_heartbeats(&self) -> VoiceLinkError {
        let mut ticks = interval(HEARTBEAT_INTERVAL);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            let _ = self.stats();
            if let Err(error) = self.send_heartbeat().await {
                return error;
            }
        }
    }

    /// The next control message from the peer. Nothing for
    /// [`VOICE_LINK_HEARTBEAT_TIMEOUT_MS`] closes the link `TIMEOUT`; a
    /// malformed frame, a grant for another direction or link, or a heartbeat
    /// or report sequence that does not increase closes it `PROTOCOL`. A frame
    /// of a tag this build does not know is answered `Unsupported` and skipped
    /// (P-FORWARD-COMPAT D6); one of a known tag holding a part this build
    /// does not know is skipped.
    pub async fn recv_control(&self) -> Result<VoiceLinkControl, VoiceLinkError> {
        loop {
            let accepted = {
                let mut reader = self.control.lock().await;
                let received = read_message::<VoiceLinkFrame>(
                    &mut reader.recv,
                    &*self.transport,
                    HEARTBEAT_TIMEOUT,
                )
                .await;
                match received {
                    Ok(frame) => self.accept_control(&mut reader, frame.kind),
                    Err(error) => Err(error),
                }
            };
            match accepted {
                Ok(control) => return Ok(control),
                Err(VoiceLinkError::UnknownControl { tag }) => {
                    if let Err(error) = self
                        .send_frame(VoiceLinkFrameKind::Unsupported { tag })
                        .await
                    {
                        return Err(self.fail(error).await);
                    }
                }
                Err(VoiceLinkError::UnsupportedControl { .. }) => {}
                Err(error) => return Err(self.fail(error).await),
            }
        }
    }

    fn accept_control(
        &self,
        reader: &mut ControlReader,
        kind: VoiceLinkFrameKind,
    ) -> Result<VoiceLinkControl, VoiceLinkError> {
        match kind {
            VoiceLinkFrameKind::MediaKeyGrant(grant) => {
                self.transcript
                    .check_media_key_grant(self.media_session_id, self.role.peer(), &grant)
                    .map_err(|_| {
                        refused(
                            VoiceLinkCloseReason::PROTOCOL,
                            "the peer's media key grant does not key its direction of this link",
                        )
                    })?;
                Ok(VoiceLinkControl::MediaKeyGrant(grant))
            }
            VoiceLinkFrameKind::ReceiverReport(report) => {
                if report.report_sequence <= reader.last_report {
                    return Err(refused(
                        VoiceLinkCloseReason::PROTOCOL,
                        "the peer's receiver report sequence did not increase",
                    ));
                }
                reader.last_report = report.report_sequence;
                Ok(VoiceLinkControl::ReceiverReport(report))
            }
            VoiceLinkFrameKind::Heartbeat { sequence } => {
                if sequence <= reader.last_heartbeat {
                    return Err(refused(
                        VoiceLinkCloseReason::PROTOCOL,
                        "the peer's heartbeat sequence did not increase",
                    ));
                }
                reader.last_heartbeat = sequence;
                Ok(VoiceLinkControl::Heartbeat)
            }
            VoiceLinkFrameKind::Close {
                reason,
                retry_after_ms,
            } => Err(VoiceLinkError::ClosedByPeer {
                reason: reason.effective(),
                retry_after_ms,
            }),
            VoiceLinkFrameKind::Stream(control) => Ok(VoiceLinkControl::Stream(control)),
            VoiceLinkFrameKind::VideoKey(grant) => {
                self.transcript
                    .check_media_key_grant(self.video_session_id, self.role.peer(), &grant)
                    .map_err(|_| {
                        refused(
                            VoiceLinkCloseReason::PROTOCOL,
                            "the peer's video key does not key its direction of this link",
                        )
                    })?;
                Ok(VoiceLinkControl::VideoKey(grant))
            }
            VoiceLinkFrameKind::Forward(control) => Ok(VoiceLinkControl::Forward(control)),
            VoiceLinkFrameKind::Soundboard(play) => Ok(VoiceLinkControl::Soundboard(play)),
            VoiceLinkFrameKind::Unsupported { tag } => Ok(VoiceLinkControl::Unsupported { tag }),
            VoiceLinkFrameKind::Unknown { tag } => Err(VoiceLinkError::UnknownControl { tag }),
        }
    }

    /// Ends the link on a failed control read and returns what to report.
    async fn fail(&self, error: VoiceLinkError) -> VoiceLinkError {
        self.note_failure(&error);
        match error {
            VoiceLinkError::Frame(GenericFrameIoError::ReadTimeout) => {
                self.close(VoiceLinkCloseReason::TIMEOUT).await;
                VoiceLinkError::HeartbeatTimeout
            }
            VoiceLinkError::Refused { reason, .. } => {
                self.close(reason).await;
                error
            }
            VoiceLinkError::ClosedByPeer { reason, .. } => {
                self.transport.close(u32::from(reason.code()), CLOSE_LABEL);
                error
            }
            error => error,
        }
    }

    /// Closes the link with `reason`: a close frame, then the connection.
    pub async fn close(&self, reason: VoiceLinkCloseReason) {
        let mut send = self.send.lock().await;
        write_close(&mut send, reason).await;
        finish(&*self.transport, &mut send, reason, true).await;
    }

    async fn send_frame(&self, kind: VoiceLinkFrameKind) -> Result<(), VoiceLinkError> {
        let frame = VoiceLinkFrame {
            version: WireVersion::new(),
            kind,
        };
        let mut send = self.send.lock().await;
        write_message(&mut send, &frame, CONTROL_WRITE_TIMEOUT).await
    }
}

impl Drop for VoiceLink {
    fn drop(&mut self) {
        let reason = VoiceLinkCloseReason::DONE;
        self.transport.close(u32::from(reason.code()), CLOSE_LABEL);
    }
}
