use std::{sync::Arc, time::Duration};

use hub_audio::{
    MediaBinding, MediaDatagram, MediaDatagramError, ReceiverReport, VoiceBitrate, VoiceLinkId,
    VoiceMediaError, decode_media_datagram, encode_media_datagram,
};
use hub_core::{
    audio_media::{
        EncryptedMediaDatagram, EncryptedMediaDatagramError, MediaControlMessage,
        SignedMediaKeyGrant, decode_encrypted_media_datagram, encode_encrypted_media_datagram,
    },
    audio_session::{AudioReceiverReport, AudioSessionParameters, AudioSessionShapeError},
    codec::CanonicalWireError,
    ids::{AccountId, DeviceId},
    soundboard::{SoundboardPlay, SoundboardRunId},
    video_media::{StreamPeer, derive_call_video_session_id},
    wire::{Ed25519PublicKey, WireVersion},
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{
    FrameIoError, HubBiStream, HubRecvStream, HubSendStream, HubTransportPath,
    live_audio::LiveAudioSession,
    read_wire_body,
    voice_link::{VOICE_DATAGRAM_BUFFER_BYTES, VoiceLinkError, voice_queue_is_stale},
    write_wire_body,
};
use iroh::endpoint::{ConnectionError, SendDatagramError, VarInt};
use tokio::{sync::mpsc, task::JoinHandle, time::Instant};

use super::{
    AudioAuthorityError, AudioMediaCipher, AudioMediaCipherError, AudioRuntimeError,
    HubAudioAuthority, LiveAudioMediaIo, MediaPeer, derive_media_scope, runtime_time_ms,
    screen_share::{CarrierPeer, DirectCarrier, ShareScope, ShareScopeKey, StreamInbox},
    soundboard::{DirectOrigin, SoundboardSetup},
    voice_engine::LinkReceiveMetrics,
    voice_session::VoiceSession,
};
use crate::HubApp;

const CONTROL_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
/// Room for the key grants and reports the call sends, and a screen share's
/// controls beside them.
const CONTROL_OUTGOING_CAPACITY: usize = 16;
const NORMAL_CLOSE_CODE: u32 = 0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveAudioSessionEnd {
    LocalStop,
    /// The link was removed from its voice session: its peer left.
    Left,
    Deadline,
    AuthorityChanged,
    /// The link failed: the peer's side closed it first or the transport broke. Its report
    /// is still logged, as the one a broken call is told by.
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LiveAudioSessionReport {
    pub end: LiveAudioSessionEnd,
    pub path: HubTransportPath,
    pub duration_ms: u64,
    pub sent_frames: u64,
    /// Ticks that played the remote sender's audio, concealment included.
    pub playout_frames: u64,
    /// Ticks of decoded audio, stretched or not.
    pub packet_frames: u64,
    /// Frames NetEq recovered from in-band FEC.
    pub fec_frames: u64,
    /// Ticks NetEq concealed or merged out of a concealment.
    pub plc_frames: u64,
    /// Ticks NetEq time-stretched (accelerate or pre-emptive expand), and of those the
    /// accelerated ones.
    pub stretched_frames: u64,
    pub accelerated_frames: u64,
    /// Audio NetEq concealed, in ms.
    pub concealed_ms: u64,
    /// NetEq's playout delay, averaged over the ticks that played audio, and its most, in ms.
    pub mean_delay_ms: u16,
    pub max_delay_ms: u16,
    pub received_frames: u64,
    pub lost_frames: u64,
    pub late_frames: u64,
    pub max_jitter_ms: u16,
    pub max_queue_frames: u16,
    /// The highest delay target NetEq set.
    pub max_target_ms: u16,
    /// The shared encoder's bitrate as the link ended and the lowest it went while the link
    /// was up, and whether in-band FEC was on at the end.
    pub final_bitrate_bps: u32,
    pub min_bitrate_bps: u32,
    pub final_fec: bool,
    pub send_pressure_drops: u64,
    pub final_rtt_ms: u16,
    /// First observed Space link failure, captured before teardown.
    pub link_failure: Option<hub_net::voice_link::VoiceLinkFailure>,
}

/// Runs a two-party DIRECT call: a voice session holding this one link,
/// ending when the link ends (local stop, deadline, authority change or
/// link loss), never on silence.
pub async fn run_live_audio_session(
    session: LiveAudioSession<HubAudioAuthority>,
    media: LiveAudioMediaIo,
) -> Result<LiveAudioSessionReport, LiveAudioTransportError> {
    let parameters = session
        .transcript()
        .hello_transcript
        .initiator_hello
        .parameters;
    let authority = session.authorization();
    let device = authority.local_device();
    let local_device = device.device_id();
    let app = Arc::clone(&authority.app);
    // The direct call's own range, 48-64 kbit/s, sits inside the negotiated one (a narrower one
    // is kept).
    let max_bps = parameters
        .context
        .max_bitrate_bps
        .min(hub_audio::DIRECT_MAX_BITRATE_BPS);
    let min_bps = parameters
        .context
        .min_bitrate_bps
        .max(hub_audio::DIRECT_MIN_BITRATE_BPS)
        .min(max_bps);
    let bitrate = VoiceBitrate {
        initial_bps: parameters.selected_bitrate_bps.clamp(min_bps, max_bps),
        min_bps,
        max_bps,
    };
    // One random soundboard run for the call: its plays count from 1.
    let mut run = [0_u8; 16];
    OsEntropy.fill(&mut run).map_err(AudioRuntimeError::from)?;
    let soundboard = SoundboardSetup::direct(
        parameters.context.session_id,
        SoundboardRunId::from_bytes(run),
        authority.local_account_id(),
        device,
        app.soundboard_clips(),
    );
    let mut voice = VoiceSession::new(&app, local_device, media, bitrate, soundboard, None)?;
    // A 1:1 call carries each frame again with the next (RED): one lost frame is recovered
    // whole, for twice the audio payload. A path that cannot carry it at the 48 kbit/s floor
    // sheds RED first, then falls to the 32 kbit/s robust floor (`hub_audio::Adaptation`).
    voice.set_redundancy(true)?;
    let link = voice.add_direct_link(session)?;
    let report = super::voice_session::spawn_voice_session(voice)
        .await
        .map_err(|_| LiveAudioTransportError::VoiceSessionEnded)??;
    report
        .links
        .into_iter()
        .find_map(|(finished, result)| (finished == link).then_some(result))
        .ok_or(LiveAudioTransportError::VoiceSessionEnded)?
}

/// One DIRECT live-audio session as a link of a voice session: its
/// per-link media key, reliable control stream and datagram path. The call
/// is the screen share hub's call (T13) while the link runs: the link goes
/// to the hub as its one peer's carrier, and its control reader hands the
/// peer's stream controls over.
pub(super) struct DirectLink {
    session: Arc<LiveAudioSession<HubAudioAuthority>>,
    /// The screen share hub's call, and the link's number there.
    share: Option<(Arc<HubApp>, ShareScopeKey, u64)>,
    parameters: AudioSessionParameters,
    peer_account_id: AccountId,
    peer_device_id: DeviceId,
    /// The peer device's generation and signing key, the only origin its
    /// soundboard plays may have.
    peer_device_generation: u32,
    peer_signing_public_key: Ed25519PublicKey,
    binding: MediaBinding,
    cipher: AudioMediaCipher,
    control_tx: mpsc::Sender<MediaControlMessage>,
    tasks: LinkTasks,
    started: Instant,
    report_sequence: u64,
    last_peer_report_sequence: u64,
    send_pressure_drops: u16,
    sent_frames: u64,
    send_pressure_total: u64,
    /// Review L2: the last round-trip time and path seen while the link was up. The report is
    /// built after the connection closed, when iroh no longer has a selected path.
    last_rtt: Option<Duration>,
    last_path: hub_net::HubTransportPath,
}

impl DirectLink {
    /// Checks the session's authority, deadline, local device and
    /// negotiated bitrate range against the voice session's, mints this
    /// link's first media key grant and starts its readers, which report to
    /// `events` under `link`.
    pub(super) fn start(
        mut session: LiveAudioSession<HubAudioAuthority>,
        local_device: DeviceId,
        bitrate: VoiceBitrate,
        link: VoiceLinkId,
        events: mpsc::Sender<LinkEvent>,
    ) -> Result<Self, LiveAudioTransportError> {
        let parameters = session
            .transcript()
            .hello_transcript
            .initiator_hello
            .parameters;
        if bitrate.min_bps < parameters.context.min_bitrate_bps
            || bitrate.max_bps > parameters.context.max_bitrate_bps
        {
            return Err(LiveAudioTransportError::VoiceLinkBitrate);
        }
        let remaining = remaining_session_time(parameters)?;
        let authority = session.authorization();
        authority.revalidate()?;
        let device = authority.local_device();
        if device.device_id() != local_device {
            return Err(LiveAudioTransportError::VoiceLinkDevice);
        }
        let app = Arc::clone(&authority.app);
        let share_device = Arc::clone(&device);
        let local_account_id = authority.local_account_id();
        let peer_account_id = authority.peer_account_id();
        let peer_entry = authority.peer_device();
        let peer = MediaPeer {
            account_id: peer_account_id,
            device_id: peer_entry.device_id,
            device_generation: peer_entry.device_generation,
            signing_public_key: peer_entry.signing_public_key,
            encryption_public_key: peer_entry.encryption_public_key,
        };
        // Sealing our frames needs only our own key, so sending can start at
        // once; the peer's grant installs its opener whenever it arrives.
        let (cipher, local_grant) = AudioMediaCipher::bootstrap(
            device,
            local_account_id,
            peer,
            parameters.context,
            &mut OsEntropy,
            runtime_time_ms()?,
        )?;
        let control = session
            .take_control()
            .ok_or(LiveAudioTransportError::MissingControl)?;
        let local = StreamPeer {
            account_id: local_account_id,
            device_id: share_device.device_id(),
        };
        let session = Arc::new(session);
        let (control_tx, control_rx) = mpsc::channel(CONTROL_OUTGOING_CAPACITY);
        let (room_id, channel_id) = derive_media_scope(parameters.context);
        let call_id = parameters.context.session_id;
        let scope = ShareScope::call(call_id, local, share_device, room_id, channel_id);
        let key = scope.key;
        app.screen_share_runtime.enter(scope);
        let carrier = DirectCarrier::new(
            Arc::clone(&session),
            control_tx.clone(),
            CarrierPeer {
                peer: StreamPeer {
                    account_id: peer.account_id,
                    device_id: peer.device_id,
                },
                device_generation: peer.device_generation,
                signing_public_key: peer.signing_public_key,
                encryption_public_key: peer.encryption_public_key,
            },
            derive_call_video_session_id(call_id),
        );
        let shared = app
            .screen_share_runtime
            .attach_link(key, Arc::new(carrier), false);
        let (share, stream_inbox) = match shared {
            Some((serial, inbox)) => (Some((app, key, serial)), Some(inbox)),
            None => (None, None),
        };
        let tasks = spawn_link_tasks(
            link,
            Arc::clone(&session),
            (control, control_rx),
            remaining,
            events,
            stream_inbox,
        );
        control_tx
            .try_send(MediaControlMessage::MediaKeyGrant(local_grant))
            .map_err(|_| LiveAudioTransportError::ControlBackpressure)?;
        Ok(Self {
            session,
            share,
            parameters,
            peer_account_id,
            peer_device_id: peer.device_id,
            peer_device_generation: peer.device_generation,
            peer_signing_public_key: peer.signing_public_key,
            binding: MediaBinding {
                session_id: *parameters.context.session_id.as_bytes(),
                transport_epoch: parameters.transport_epoch,
            },
            cipher,
            control_tx,
            tasks,
            started: Instant::now(),
            last_rtt: None,
            last_path: hub_net::HubTransportPath::Unknown,
            report_sequence: 1,
            last_peer_report_sequence: 0,
            send_pressure_drops: 0,
            sent_frames: 0,
            send_pressure_total: 0,
        })
    }

    pub(super) const fn binding(&self) -> MediaBinding {
        self.binding
    }

    /// The account on the other end of the call.
    pub(super) const fn peer_account_id(&self) -> AccountId {
        self.peer_account_id
    }

    /// The device on the other end of the call.
    pub(super) const fn peer_device_id(&self) -> DeviceId {
        self.peer_device_id
    }

    /// The peer device as a soundboard play's origin.
    pub(super) const fn soundboard_origin(&self) -> DirectOrigin {
        DirectOrigin {
            account_id: self.peer_account_id,
            device_id: self.peer_device_id,
            device_generation: self.peer_device_generation,
            signing_key: self.peer_signing_public_key,
        }
    }

    /// Sends this device's soundboard play on the control stream. A play is
    /// best effort: one that finds the control queue full is dropped, never
    /// the call.
    pub(super) fn send_soundboard(&self, play: &SoundboardPlay) {
        if self
            .control_tx
            .try_send(MediaControlMessage::Soundboard(play.clone()))
            .is_err()
        {
            tracing::debug!("live audio: a soundboard play found the control queue full");
        }
    }

    /// Seals one frame under this link's key and sends it as a datagram.
    pub(super) fn send_media(
        &mut self,
        frame: &MediaDatagram,
        now_ms: u64,
    ) -> Result<(), LiveAudioTransportError> {
        let datagram = seal_media_datagram(&mut self.cipher, frame, now_ms)?;
        let connection = self.session.connection();
        let maximum = connection
            .max_datagram_size()
            .ok_or(LiveAudioTransportError::DatagramsUnavailable)?;
        if datagram.len() > maximum {
            return Err(LiveAudioTransportError::DatagramTooLarge {
                actual: datagram.len(),
                maximum,
            });
        }
        let queued =
            VOICE_DATAGRAM_BUFFER_BYTES.saturating_sub(connection.datagram_send_buffer_space());
        if voice_queue_is_stale(queued, datagram.len()) {
            self.send_pressure_drops = self
                .send_pressure_drops
                .saturating_add(1)
                .min(hub_audio::RECEIVER_REPORT_MAX_FRAMES);
            self.send_pressure_total = self.send_pressure_total.saturating_add(1);
            return Ok(());
        }
        connection.send_datagram(datagram)?;
        self.sent_frames = self.sent_frames.saturating_add(1);
        Ok(())
    }

    /// Opens one frame from the peer. `None` for a duplicate, a frame
    /// reordered too far, one under an unknown key epoch or a forgery: it
    /// never reaches the jitter buffer or decoder.
    pub(super) fn open_media(
        &mut self,
        envelope: &EncryptedMediaDatagram,
        now_ms: u64,
    ) -> Result<Option<MediaDatagram>, LiveAudioTransportError> {
        let Ok(plaintext) = self.cipher.open_frame(envelope, now_ms) else {
            return Ok(None);
        };
        Ok(Some(decode_media_datagram(&plaintext, self.binding)?))
    }

    /// Sends our receiver report about the peer's frames.
    pub(super) fn send_report(
        &mut self,
        report: ReceiverReport,
    ) -> Result<(), LiveAudioTransportError> {
        let wire = wire_report(self.report_sequence, self.parameters, report);
        wire.validate_exact(self.parameters)?;
        self.control_tx
            .try_send(MediaControlMessage::ReceiverReport(wire))
            .map_err(|_| LiveAudioTransportError::ControlBackpressure)?;
        self.report_sequence = self
            .report_sequence
            .checked_add(1)
            .ok_or(LiveAudioTransportError::ReportSequenceExhausted)?;
        Ok(())
    }

    /// Turns the peer's report about our frames into sender feedback,
    /// adding our own send pressure and round-trip time.
    pub(super) fn accept_peer_report(
        &mut self,
        report: AudioReceiverReport,
    ) -> Result<ReceiverReport, LiveAudioTransportError> {
        report.validate_exact(self.parameters)?;
        if report.report_sequence <= self.last_peer_report_sequence {
            return Err(LiveAudioTransportError::StaleReceiverReport);
        }
        self.note_path();
        let feedback = engine_report(
            report,
            self.send_pressure_drops,
            selected_rtt_ms(self.last_rtt),
        );
        self.send_pressure_drops = 0;
        self.last_peer_report_sequence = report.report_sequence;
        Ok(feedback)
    }

    /// Installs the peer's media key grant, answering a new epoch with ours.
    pub(super) fn accept_key_grant(
        &mut self,
        grant: &SignedMediaKeyGrant,
        now_ms: u64,
    ) -> Result<(), LiveAudioTransportError> {
        if let Some(reply) = self
            .cipher
            .install_peer_grant(grant, now_ms, &mut OsEntropy)?
        {
            self.control_tx
                .try_send(MediaControlMessage::MediaKeyGrant(reply))
                .map_err(|_| LiveAudioTransportError::ControlBackpressure)?;
        }
        Ok(())
    }

    /// Starts rotating this link's outgoing media key. A rotation already
    /// running or a full control queue waits for the next tick.
    pub(super) fn rotate_key(&mut self, now_ms: u64) -> Result<(), LiveAudioTransportError> {
        match self.cipher.begin_rotation(&mut OsEntropy, now_ms) {
            Ok(grant) => {
                if self
                    .control_tx
                    .try_send(MediaControlMessage::MediaKeyGrant(grant))
                    .is_err()
                {
                    // The peer never gets this grant, so the rotation must not
                    // go live on its deadline; the next tick starts afresh.
                    self.cipher.abort_rotation();
                }
                Ok(())
            }
            Err(AudioMediaCipherError::RotationInProgress) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// The Unix millisecond the call ends at the latest.
    pub(super) const fn absolute_deadline_ms(&self) -> u64 {
        self.parameters.absolute_deadline_ms
    }

    /// What rechecking the call's authority and deadline needs, to run where
    /// reading the store blocks no audio.
    pub(super) fn rechecker(&self) -> DirectRecheck {
        DirectRecheck {
            authority: self.session.authorization().clone(),
            absolute_deadline_ms: self.parameters.absolute_deadline_ms,
        }
    }

    /// Keeps the current round-trip time and path while the link is up (L2).
    fn note_path(&mut self) {
        let connection = self.session.connection();
        if let Some(rtt) = connection.selected_rtt() {
            self.last_rtt = Some(rtt);
        }
        let path = connection.selected_transport().path;
        if path != hub_net::HubTransportPath::Unknown {
            self.last_path = path;
        }
    }

    /// Closes the link and reports it with its remote sender's totals.
    pub(super) fn finish(
        mut self,
        end: LiveAudioSessionEnd,
        receive: LinkReceiveMetrics,
    ) -> LiveAudioSessionReport {
        // L2: a link still up reports what it sees now; one already closed reports the last
        // round-trip time and path it saw, and why its connection closed.
        self.note_path();
        let link_failure = self
            .session
            .connection()
            .close_reason()
            .map(|reason| hub_net::voice_link::VoiceLinkFailure::from_close(&reason));
        let report = LiveAudioSessionReport {
            end,
            path: self.last_path,
            duration_ms: duration_ms(self.started.elapsed()),
            sent_frames: self.sent_frames,
            playout_frames: receive.playout_frames,
            packet_frames: receive.packet_frames,
            fec_frames: receive.fec_frames,
            plc_frames: receive.plc_frames,
            stretched_frames: receive.stretched_frames,
            accelerated_frames: receive.accelerated_frames,
            concealed_ms: receive.concealed_ms,
            mean_delay_ms: receive.mean_delay_ms,
            max_delay_ms: receive.max_delay_ms,
            received_frames: receive.received_frames,
            lost_frames: receive.lost_frames,
            late_frames: receive.late_frames,
            max_jitter_ms: receive.max_jitter_ms,
            max_queue_frames: receive.max_queue_frames,
            max_target_ms: receive.max_target_ms,
            final_bitrate_bps: 0,
            min_bitrate_bps: 0,
            final_fec: false,
            send_pressure_drops: self.send_pressure_total,
            final_rtt_ms: selected_rtt_ms(self.last_rtt),
            link_failure,
        };
        self.close();
        report
    }

    /// Stops the link's readers and closes its connection; the call's
    /// screen share ends with it.
    pub(super) fn close(self) {
        self.tasks.abort();
        if let Some((app, key, serial)) = &self.share {
            app.screen_share_runtime.detach_link(*key, *serial);
            app.screen_share_runtime.leave(*key);
        }
        self.session.connection().close(
            VarInt::from_u32(NORMAL_CLOSE_CODE),
            b"live audio session ended",
        );
    }
}

/// Seals one voice frame under a link's media key into its encrypted
/// datagram: the one per-link cost of fanning a frame out.
pub(super) fn seal_media_datagram(
    cipher: &mut AudioMediaCipher,
    frame: &MediaDatagram,
    now_ms: u64,
) -> Result<Vec<u8>, LiveAudioTransportError> {
    let plaintext = encode_media_datagram(frame)?;
    let envelope = cipher.seal_frame(&plaintext, now_ms)?;
    Ok(encode_encrypted_media_datagram(&envelope)?)
}

/// What one link's reader tasks hand to their voice session.
pub(super) struct LinkEvent {
    pub(super) link: VoiceLinkId,
    pub(super) kind: LinkEventKind,
}

// Reader events use a bounded queue; keep grant ownership inline without per-grant allocation.
#[allow(clippy::large_enum_variant)]
pub(super) enum LinkEventKind {
    Media(EncryptedMediaDatagram),
    Report(AudioReceiverReport),
    /// A Space voice link peer's report on our frames, already sender
    /// feedback: its link checked the report's order and bounds.
    Feedback(ReceiverReport),
    MediaKeyGrant(SignedMediaKeyGrant),
    /// A soundboard play, its origin still to be checked by the session.
    Soundboard(SoundboardPlay),
    Failed(LiveAudioTransportError),
}

fn wire_report(
    report_sequence: u64,
    parameters: AudioSessionParameters,
    report: ReceiverReport,
) -> AudioReceiverReport {
    AudioReceiverReport {
        version: WireVersion::new(),
        session_id: parameters.context.session_id,
        transport_epoch: parameters.transport_epoch,
        report_sequence,
        highest_sequence: report.highest_sequence,
        interval_ms: report.interval_ms,
        received_frames: report.received_frames,
        lost_frames: report.lost_frames,
        late_frames: report.late_frames,
        queue_depth_frames: u16::from(report.queue_frames),
        jitter_us: u32::from(report.jitter_ms) * 1_000,
    }
}

fn engine_report(
    report: AudioReceiverReport,
    send_pressure_drops: u16,
    rtt_ms: u16,
) -> ReceiverReport {
    ReceiverReport {
        transport_epoch: report.transport_epoch,
        highest_sequence: report.highest_sequence,
        received_frames: report.received_frames,
        lost_frames: report.lost_frames,
        late_frames: report.late_frames,
        jitter_ms: u16::try_from(report.jitter_us.div_ceil(1_000))
            .unwrap_or(u16::MAX)
            .min(hub_audio::RECEIVER_REPORT_MAX_JITTER_MS),
        queue_frames: u8::try_from(report.queue_depth_frames).unwrap_or(u8::MAX),
        send_pressure_drops,
        rtt_ms,
        interval_ms: report.interval_ms,
    }
}

pub(super) fn selected_rtt_ms(rtt: Option<Duration>) -> u16 {
    rtt.map(|duration| {
        u16::try_from(duration.as_millis())
            .unwrap_or(u16::MAX)
            .max(1)
    })
    .unwrap_or(0)
    .min(hub_audio::RECEIVER_REPORT_MAX_RTT_MS)
}

pub(super) fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn remaining_session_time(
    parameters: AudioSessionParameters,
) -> Result<Duration, LiveAudioTransportError> {
    let now_ms = runtime_time_ms()?;
    let remaining_ms = parameters
        .absolute_deadline_ms
        .checked_sub(now_ms)
        .filter(|remaining| *remaining > 0)
        .ok_or(LiveAudioTransportError::Expired)?;
    Ok(Duration::from_millis(remaining_ms))
}

/// The link's tasks: its control reader, which hands a screen share's
/// controls to `stream_inbox`, its control writer and its datagram reader.
fn spawn_link_tasks(
    link: VoiceLinkId,
    session: Arc<LiveAudioSession<HubAudioAuthority>>,
    (control, control_rx): (HubBiStream, mpsc::Receiver<MediaControlMessage>),
    read_timeout: Duration,
    events: mpsc::Sender<LinkEvent>,
    stream_inbox: Option<StreamInbox>,
) -> LinkTasks {
    let (mut send, mut receive) = control.into_parts();
    let reader_events = events.clone();
    let writer_events = events.clone();
    let reader = tokio::spawn(async move {
        run_control_reader(
            link,
            &mut receive,
            read_timeout,
            reader_events,
            stream_inbox,
        )
        .await;
    });
    let writer = tokio::spawn(async move {
        run_control_writer(link, &mut send, control_rx, writer_events).await;
    });
    let datagrams = tokio::spawn(async move {
        run_datagram_reader(link, session, events).await;
    });
    LinkTasks(vec![reader, writer, datagrams])
}

async fn run_control_reader(
    link: VoiceLinkId,
    receive: &mut HubRecvStream,
    read_timeout: Duration,
    events: mpsc::Sender<LinkEvent>,
    stream_inbox: Option<StreamInbox>,
) {
    let now = tokio::time::Instant::now();
    let mut reports = super::ForwardAdmission::with_burst(now, super::RECEIVER_REPORT_BURST);
    let mut streams = super::ForwardAdmission::with_burst(now, super::STREAM_CONTROL_BURST);
    loop {
        let read = read_wire_body::<MediaControlMessage>(receive.recv_mut(), read_timeout).await;
        let kind = match read {
            // A newer peer's control is skipped and the call goes on; the
            // stream controls' budget bounds a flood of them.
            read if unreadable_control(&read) => {
                let allowed = match &read {
                    Ok(message) => control_budget_allows(
                        message,
                        &mut reports,
                        &mut streams,
                        tokio::time::Instant::now(),
                    ),
                    Err(_) => streams.admit(tokio::time::Instant::now()),
                };
                if allowed {
                    continue;
                }
                LinkEventKind::Failed(LiveAudioTransportError::ControlFlood)
            }
            // A flood of reports or stream controls ends only this link (code review P5 #6).
            Ok(message) => {
                if !control_budget_allows(
                    &message,
                    &mut reports,
                    &mut streams,
                    tokio::time::Instant::now(),
                ) {
                    LinkEventKind::Failed(LiveAudioTransportError::ControlFlood)
                } else {
                    match message {
                        MediaControlMessage::ReceiverReport(report) => {
                            LinkEventKind::Report(report)
                        }
                        MediaControlMessage::MediaKeyGrant(grant) => {
                            LinkEventKind::MediaKeyGrant(grant)
                        }
                        MediaControlMessage::VideoKey(grant) => {
                            if let Some(inbox) = &stream_inbox {
                                inbox.deliver_video_key(grant);
                            }
                            continue;
                        }
                        MediaControlMessage::Stream(control) => {
                            if let Some(inbox) = &stream_inbox {
                                inbox.deliver(control);
                            }
                            continue;
                        }
                        MediaControlMessage::Soundboard(play) => LinkEventKind::Soundboard(play),
                        // Taken by the first arm.
                        MediaControlMessage::Unknown { .. } => continue,
                    }
                }
            }
            Err(error) => LinkEventKind::Failed(error.into()),
        };
        let failed = matches!(kind, LinkEventKind::Failed(_));
        if events.send(LinkEvent { link, kind }).await.is_err() || failed {
            return;
        }
    }
}

/// Whether `message` fits the reader's per-link budget. Every control shares
/// the stream-control budget, reports keep their own tighter one too, and a
/// video or media key grant shares the stream budget (MD-3): each grant
/// costs the receiver one signature check and one key open. A normal
/// rotation of one key a minute never comes near it.
fn control_budget_allows(
    message: &MediaControlMessage,
    reports: &mut super::ForwardAdmission,
    streams: &mut super::ForwardAdmission,
    now: tokio::time::Instant,
) -> bool {
    match message {
        MediaControlMessage::ReceiverReport(_) => reports.admit(now) && streams.admit(now),
        MediaControlMessage::Stream(_)
        | MediaControlMessage::MediaKeyGrant(_)
        | MediaControlMessage::VideoKey(_)
        | MediaControlMessage::Soundboard(_)
        | MediaControlMessage::Unknown { .. } => streams.admit(now),
    }
}

/// Whether `read` is a control a newer peer sent that this build cannot
/// read: of a kind it does not know, or holding a critical field or a nested
/// kind it does not know (P-FORWARD-COMPAT). The whole frame was read, so the
/// stream stays in step; a malformed control still ends the link.
fn unreadable_control(read: &Result<MediaControlMessage, FrameIoError>) -> bool {
    matches!(
        read,
        Ok(MediaControlMessage::Unknown { .. })
            | Err(FrameIoError::Canonical(CanonicalWireError::Unknown(_)))
    )
}

async fn run_control_writer(
    link: VoiceLinkId,
    send: &mut HubSendStream,
    mut outgoing: mpsc::Receiver<MediaControlMessage>,
    events: mpsc::Sender<LinkEvent>,
) {
    while let Some(message) = outgoing.recv().await {
        if let Err(error) = write_wire_body(send.send_mut(), &message, CONTROL_WRITE_TIMEOUT).await
        {
            let kind = LinkEventKind::Failed(error.into());
            let _ = events.send(LinkEvent { link, kind }).await;
            return;
        }
    }
}

async fn run_datagram_reader(
    link: VoiceLinkId,
    session: Arc<LiveAudioSession<HubAudioAuthority>>,
    events: mpsc::Sender<LinkEvent>,
) {
    loop {
        let kind = match session.connection().read_datagram().await {
            Ok(datagram) => match decode_encrypted_media_datagram(&datagram) {
                Ok(envelope) => LinkEventKind::Media(envelope),
                // A newer peer's datagram is dropped, as unreliable media may be.
                Err(error) if error.is_unknown() => continue,
                Err(error) => LinkEventKind::Failed(error.into()),
            },
            Err(error) => LinkEventKind::Failed(LiveAudioTransportError::DatagramRead(error)),
        };
        let failed = matches!(kind, LinkEventKind::Failed(_));
        if events.send(LinkEvent { link, kind }).await.is_err() || failed {
            return;
        }
    }
}

/// One link's reader and writer tasks, aborted when the link ends.
pub(super) struct LinkTasks(pub(super) Vec<JoinHandle<()>>);

impl LinkTasks {
    pub(super) fn abort(mut self) {
        for task in self.0.drain(..) {
            task.abort();
        }
    }
}

impl Drop for LinkTasks {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

/// A DIRECT call's authority and deadline, rechecked off the audio thread.
pub(super) struct DirectRecheck {
    authority: HubAudioAuthority,
    absolute_deadline_ms: u64,
}

impl DirectRecheck {
    /// Rechecks the call's authority and deadline, reading the store: `Some`
    /// when the link ends.
    pub(super) fn recheck(&self) -> Result<Option<LiveAudioSessionEnd>, LiveAudioTransportError> {
        let now_ms = runtime_time_ms()?;
        match self.authority.revalidate() {
            Ok(()) if now_ms >= self.absolute_deadline_ms => {
                Ok(Some(LiveAudioSessionEnd::Deadline))
            }
            Ok(()) => Ok(None),
            Err(AudioAuthorityError::Changed) => Ok(Some(LiveAudioSessionEnd::AuthorityChanged)),
            Err(error) => Err(error.into()),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LiveAudioTransportError {
    #[error("live-audio session control stream is unavailable")]
    MissingControl,
    #[error("live-audio session deadline elapsed before media start")]
    Expired,
    #[error("live-audio datagrams are unavailable on this connection")]
    DatagramsUnavailable,
    #[error("live-audio datagram is {actual} bytes but current path permits {maximum}")]
    DatagramTooLarge { actual: usize, maximum: usize },
    #[error("live-audio reliable control writer is backpressured")]
    ControlBackpressure,
    #[error("live-audio reliable control task ended")]
    ControlClosed,
    #[error("the peer sent controls faster than a link allows")]
    ControlFlood,
    #[error("live-audio receiver report sequence is stale")]
    StaleReceiverReport,
    #[error("live-audio receiver report sequence exhausted")]
    ReportSequenceExhausted,
    #[error("this device already has an active voice session")]
    VoiceSessionActive,
    #[error("the voice session has ended")]
    VoiceSessionEnded,
    #[error("the voice session holds no such link")]
    UnknownVoiceLink,
    #[error("the voice session is full")]
    VoiceLinkCapacity,
    #[error("the voice link belongs to another local device")]
    VoiceLinkDevice,
    #[error("the voice link's negotiated bitrate range does not admit the session's")]
    VoiceLinkBitrate,
    #[error(transparent)]
    Authority(#[from] AudioAuthorityError),
    #[error(transparent)]
    Runtime(#[from] super::AudioRuntimeError),
    #[error(transparent)]
    Media(#[from] VoiceMediaError),
    #[error(transparent)]
    Datagram(#[from] MediaDatagramError),
    #[error("live-audio datagram receive failed: {0}")]
    DatagramRead(ConnectionError),
    #[error(transparent)]
    DatagramSend(#[from] SendDatagramError),
    #[error(transparent)]
    Report(#[from] AudioSessionShapeError),
    #[error(transparent)]
    Control(#[from] FrameIoError),
    #[error(transparent)]
    MediaCipher(#[from] AudioMediaCipherError),
    #[error(transparent)]
    EncryptedEnvelope(#[from] EncryptedMediaDatagramError),
    /// A Space voice link failed or its peer closed it.
    #[error(transparent)]
    VoiceLink(#[from] VoiceLinkError),
    /// A large call's bundle of signed frames did not encode
    /// (P-VOICE-FORWARDERS).
    #[error(transparent)]
    VoiceBundle(#[from] hub_core::voice_bundle::VoiceBundleError),
    /// This device's own frame did not sign.
    #[error(transparent)]
    VoiceFrameSignature(#[from] hub_crypto::CryptoError),
}

#[cfg(test)]
mod tests;
