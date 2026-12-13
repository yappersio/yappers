//! One Space voice link (plan slices V5b and V5c, ADR 0055 owner decisions
//! 43 and 48) as a link of a voice session, beside the DIRECT call's
//! [`super::transport::DirectLink`].
//!
//! The link's media cipher is bound to its media session id (derived from
//! its transcript) and to the room and voice channel its hellos name. Our
//! grant goes out on the link's control frames as the link joins, the
//! peer's is installed as it arrives (the link has already checked that it
//! keys exactly the peer's direction), and both rotate on the session's
//! 60-second tick. Receiver reports go out every report interval with a
//! bitrate hint; heartbeats keep the link alive. Media moves as the link's
//! datagrams over whatever path the connection currently has, direct or
//! relayed: some pairs (a hard NAT on one side, or a peer in RelayOnly mode)
//! never get a direct path, and their audio crosses the relay instead of
//! going silent. A path watcher only logs each change; it never closes the
//! link for the path it is on.
//!
//! A frame from a peer whose current voice standing is Listen, or whose
//! account the local account blocked (plan slice S40), is dropped before it
//! is opened, so it never reaches the jitter buffer; both are read by
//! whoever added the link, never taken from the peer.
//!
//! The link's control reader hands a screen share's controls (T13) to the
//! link's stream inbox, the call's share hub; the share runs its own video
//! streams on the link beside the voice session. A soundboard play goes to
//! the voice session, which checks its origin itself: on a forwarder link it
//! may be another participant's.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use hub_audio::{
    MediaBinding, MediaDatagram, ReceiverReport, VoiceBitrate, VoiceLinkId, decode_media_datagram,
    encode_media_datagram,
};
use hub_core::{
    audio_media::{EncryptedMediaDatagram, SignedMediaKeyGrant},
    ids::{AccountId, AudioSessionId, DeviceId},
    limits::{AUDIO_JITTER_BUFFER_FRAMES, AUDIO_RECEIVER_REPORT_JITTER_US},
    soundboard::SoundboardPlay,
    voice_bundle::{VoiceBundleEntry, decode_voice_bundle, encode_voice_bundle},
    voice_link::{ForwardControl, VoiceLinkCloseReason, VoiceLinkReceiverReport},
    voice_state::VoiceJoinId,
    wire::{AudioCodecProfile, X25519PublicKey},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::voice_link::{MediaSend, VoiceLink, VoiceLinkControl, VoiceLinkError};
use tokio::{sync::mpsc, time::Instant};

use super::{
    AudioMediaCipher, AudioMediaCipherError, LiveAudioSessionEnd, LiveAudioSessionReport,
    LiveAudioTransportError, MediaPeer, MediaScope, runtime_time_ms,
    screen_share::StreamInbox,
    transport::{LinkEvent, LinkEventKind, LinkTasks, duration_ms, selected_rtt_ms},
    voice_engine::LinkReceiveMetrics,
};

/// Room for a report per speaker heard over the link each interval, as a
/// forwarder link carries several, beside its grants.
const CONTROL_OUTGOING_CAPACITY: usize = 16;

/// What a Space voice link joins a voice session with: the open link, this
/// device's keys, the peer device's encryption key from its account's
/// current manifest, whether its frames are played now, and where to report
/// how the link ends.
pub(crate) struct SpaceLinkSetup {
    pub(crate) link: Arc<VoiceLink>,
    pub(crate) local_device: Arc<DeviceKeyBundle>,
    pub(crate) peer_encryption_public_key: X25519PublicKey,
    /// The peer's frames are played: its current voice standing is Speak
    /// and the local account has not blocked it; kept current by whoever
    /// added the link.
    pub(crate) peer_heard: Arc<AtomicBool>,
    pub(crate) ended: mpsc::UnboundedSender<SpaceLinkEnded>,
    /// Where the peer's screen share controls go, when the call's share hub
    /// took the link.
    pub(crate) stream_inbox: Option<StreamInbox>,
    /// Where the peer's forward attachment controls go (P-VOICE-FORWARDERS).
    pub(crate) forward_inbox: super::ForwardControlInbox,
}

/// A forward attachment control the peer of `link` sent (P-VOICE-FORWARDERS).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ForwardInbound {
    pub(crate) link: VoiceLinkId,
    pub(crate) control: ForwardControl,
}

/// What one opened datagram of the peer's carries.
pub(super) enum SpaceIncoming {
    /// The peer's own frame.
    Frame(MediaDatagram),
    /// A large call's bundle of signed frames, checked by the voice session.
    Bundle(Vec<VoiceBundleEntry>),
}

/// A Space voice link left its voice session: it was removed, the session
/// stopped, or it failed (a heartbeat timeout, a transport or protocol
/// failure, or the peer closed it). Whoever added it retries the same way
/// whichever it was, so the report names only the link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SpaceLinkEnded {
    pub(crate) link: VoiceLinkId,
}

/// What the link's writer task sends on the control stream.
// The four-slot control queue carries grants inline without an allocation per send.
#[allow(clippy::large_enum_variant)]
enum SpaceControl {
    Grant(SignedMediaKeyGrant),
    Report(VoiceLinkReceiverReport),
    Soundboard(SoundboardPlay),
}

/// One Space voice link as a link of a voice session (see the module doc).
pub(super) struct SpaceLink {
    link: Arc<VoiceLink>,
    peer_account_id: AccountId,
    peer_device_id: DeviceId,
    peer_join_id: VoiceJoinId,
    binding: MediaBinding,
    cipher: AudioMediaCipher,
    control_tx: mpsc::Sender<SpaceControl>,
    tasks: LinkTasks,
    peer_heard: Arc<AtomicBool>,
    ended: mpsc::UnboundedSender<SpaceLinkEnded>,
    id: VoiceLinkId,
    started: Instant,
    report_sequence: u64,
    sent_frames: u64,
    send_pressure_drops: u16,
    send_pressure_total: u64,
    /// The app's runtime the link started on: its tasks and its closing run
    /// there, never on the voice session's own runtime, which ends with the
    /// session.
    runtime: tokio::runtime::Handle,
}

impl SpaceLink {
    /// Checks that the link is `local_device`'s, mints its first media key
    /// grant under the link's media session, room and voice channel, and
    /// starts its tasks, which report to `events` under `id`. Runs on the app's
    /// runtime (a voice session enters it), where the tasks and the closing run.
    pub(super) fn start(
        setup: SpaceLinkSetup,
        local_device: DeviceId,
        id: VoiceLinkId,
        events: mpsc::Sender<LinkEvent>,
    ) -> Result<Self, LiveAudioTransportError> {
        let SpaceLinkSetup {
            link,
            local_device: device,
            peer_encryption_public_key,
            peer_heard,
            ended,
            stream_inbox,
            forward_inbox,
        } = setup;
        let local = link.local_hello().clone();
        let peer = link.peer_hello().clone();
        if device.device_id() != local_device || local.device_id != local_device {
            return Err(LiveAudioTransportError::VoiceLinkDevice);
        }
        let media_peer = MediaPeer {
            account_id: peer.account_id,
            device_id: peer.device_id,
            device_generation: peer.device_generation,
            signing_public_key: peer.device_signing_public_key,
            encryption_public_key: peer_encryption_public_key,
        };
        let session_id = link.media_session_id();
        let scope = MediaScope {
            session_id,
            room_id: local.room_id,
            channel_id: local.channel_id,
            codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        };
        // Sealing our frames needs only our own key, so sending can start at
        // once; the peer's grant installs its opener whenever it arrives.
        let (cipher, local_grant) = AudioMediaCipher::bootstrap_in(
            device,
            local.account_id,
            media_peer,
            scope,
            &mut OsEntropy,
            runtime_time_ms()?,
        )?;
        let binding = MediaBinding {
            session_id: *session_id.as_bytes(),
            transport_epoch: transport_epoch(session_id),
        };
        let (control_tx, tasks) = spawn_space_link_tasks(
            id,
            Arc::clone(&link),
            binding.transport_epoch,
            events,
            stream_inbox,
            forward_inbox,
        );
        control_tx
            .try_send(SpaceControl::Grant(local_grant))
            .map_err(|_| LiveAudioTransportError::ControlBackpressure)?;
        Ok(Self {
            peer_account_id: peer.account_id,
            peer_device_id: peer.device_id,
            peer_join_id: peer.join_id,
            link,
            binding,
            cipher,
            control_tx,
            tasks,
            peer_heard,
            ended,
            id,
            started: Instant::now(),
            report_sequence: 1,
            sent_frames: 0,
            send_pressure_drops: 0,
            send_pressure_total: 0,
            runtime: tokio::runtime::Handle::current(),
        })
    }

    pub(super) const fn binding(&self) -> MediaBinding {
        self.binding
    }

    /// The account whose device is on the other end of the link.
    pub(super) const fn peer_account_id(&self) -> AccountId {
        self.peer_account_id
    }

    /// The device on the other end of the link.
    pub(super) const fn peer_device_id(&self) -> DeviceId {
        self.peer_device_id
    }

    /// The peer's join of the voice channel, the one its own signed frames name.
    pub(super) const fn peer_join_id(&self) -> VoiceJoinId {
        self.peer_join_id
    }

    /// Whether the peer's own frames play here now.
    pub(super) fn peer_heard(&self) -> bool {
        self.peer_heard.load(Ordering::Acquire)
    }

    /// Seals one frame under this link's key and sends it over whatever path
    /// the connection currently has.
    pub(super) fn send_media(
        &mut self,
        frame: &MediaDatagram,
        now_ms: u64,
    ) -> Result<(), LiveAudioTransportError> {
        let plaintext = encode_media_datagram(frame)?;
        let envelope = self.cipher.seal_frame(&plaintext, now_ms)?;
        self.sent_or_skipped(self.link.send_media(&envelope)?);
        Ok(())
    }

    /// Seals one bundle of signed voice frames (P-VOICE-FORWARDERS) under this
    /// link's key and sends it: empty, a forwarder's keepalive.
    pub(super) fn send_bundle(
        &mut self,
        entries: &[VoiceBundleEntry],
        now_ms: u64,
    ) -> Result<(), LiveAudioTransportError> {
        let plaintext = encode_voice_bundle(entries)?;
        let envelope = self.cipher.seal_frame_as(
            &plaintext,
            AudioCodecProfile::VOICE_BUNDLE_OPUS_20MS,
            now_ms,
        )?;
        self.sent_or_skipped(self.link.send_media(&envelope)?);
        Ok(())
    }

    /// Counts one frame the link sent, or one it skipped as stale as send
    /// pressure: a skipped frame would have arrived too late to play.
    fn sent_or_skipped(&mut self, sent: MediaSend) {
        match sent {
            MediaSend::Sent => self.sent_frames = self.sent_frames.saturating_add(1),
            MediaSend::SkippedStale => {
                self.send_pressure_drops = self
                    .send_pressure_drops
                    .saturating_add(1)
                    .min(hub_audio::RECEIVER_REPORT_MAX_FRAMES);
                self.send_pressure_total = self.send_pressure_total.saturating_add(1);
            }
        }
    }

    /// The send pressure since the last report, zeroing it.
    pub(super) fn take_send_pressure(&mut self) -> u16 {
        let drops = self.send_pressure_drops;
        self.send_pressure_drops = 0;
        drops
    }

    #[cfg(test)]
    pub(super) const fn sent_frames(&self) -> u64 {
        self.sent_frames
    }

    /// Opens one datagram from the peer. `None` for a duplicate, a frame
    /// reordered too far, one under an unknown key epoch, a forgery or a
    /// malformed bundle, and for the peer's own frame while it may only
    /// listen or the local account blocked it: none reaches the jitter
    /// buffer or decoder. A bundle's entries are each the voice session's
    /// to check, since a forwarder's bundle carries other speakers.
    pub(super) fn open_media(
        &mut self,
        envelope: &EncryptedMediaDatagram,
        now_ms: u64,
    ) -> Result<Option<SpaceIncoming>, LiveAudioTransportError> {
        let bundle = envelope.codec == AudioCodecProfile::VOICE_BUNDLE_OPUS_20MS;
        if !bundle && !self.peer_heard() {
            return Ok(None);
        }
        let Ok(plaintext) = self.cipher.open_frame(envelope, now_ms) else {
            return Ok(None);
        };
        if bundle {
            return Ok(decode_voice_bundle(&plaintext)
                .ok()
                .map(SpaceIncoming::Bundle));
        }
        Ok(Some(SpaceIncoming::Frame(decode_media_datagram(
            &plaintext,
            self.binding,
        )?)))
    }

    /// Sends our receiver report about the peer's frames, with the bitrate
    /// we ask the peer to send us at.
    pub(super) fn send_report(
        &mut self,
        report: ReceiverReport,
    ) -> Result<(), LiveAudioTransportError> {
        let queue_depth_frames = u16::from(report.queue_frames);
        let jitter_us = u32::from(report.jitter_ms) * 1_000;
        let wire = VoiceLinkReceiverReport {
            report_sequence: self.report_sequence,
            highest_sequence: report.highest_sequence,
            interval_ms: report.interval_ms,
            received_frames: report.received_frames,
            lost_frames: report.lost_frames,
            late_frames: report.late_frames,
            queue_depth_frames: queue_depth_frames.min(AUDIO_JITTER_BUFFER_FRAMES),
            jitter_us: jitter_us.min(AUDIO_RECEIVER_REPORT_JITTER_US),
            bitrate_hint_bps: VoiceBitrate::default().initial_bps,
        };
        wire.validate_shape().map_err(VoiceLinkError::from)?;
        self.control_tx
            .try_send(SpaceControl::Report(wire))
            .map_err(|_| LiveAudioTransportError::ControlBackpressure)?;
        self.report_sequence = self
            .report_sequence
            .checked_add(1)
            .ok_or(LiveAudioTransportError::ReportSequenceExhausted)?;
        Ok(())
    }

    /// Sends a soundboard play, this device's or one it relays, unchanged.
    /// A play is best effort: one that finds the control queue full is
    /// dropped, never the link.
    pub(super) fn send_soundboard(&self, play: &SoundboardPlay) {
        if self
            .control_tx
            .try_send(SpaceControl::Soundboard(play.clone()))
            .is_err()
        {
            tracing::debug!("space voice link: a soundboard play found the control queue full");
        }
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
                .try_send(SpaceControl::Grant(reply))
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
                    .try_send(SpaceControl::Grant(grant))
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

    /// Closes the link and reports it with its remote sender's totals.
    pub(super) fn finish(
        self,
        end: LiveAudioSessionEnd,
        receive: LinkReceiveMetrics,
    ) -> LiveAudioSessionReport {
        let report = LiveAudioSessionReport {
            end,
            path: self.link.path(),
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
            final_rtt_ms: selected_rtt_ms(self.link.last_rtt()),
            link_failure: self.link.failure(),
        };
        self.close();
        report
    }

    /// Stops the link's tasks, closes it `DONE` -- a no-op when it is closed
    /// already -- and reports that it ended to whoever added it.
    pub(super) fn close(self) {
        self.tasks.abort();
        let link = self.link;
        self.runtime.spawn(async move {
            link.close(VoiceLinkCloseReason::DONE).await;
        });
        let _ = self.ended.send(SpaceLinkEnded { link: self.id });
    }
}

/// The transport epoch of a Space voice link's media frames: the first four
/// bytes of its media session id, never zero. Both ends derive the same.
fn transport_epoch(session_id: AudioSessionId) -> u32 {
    let bytes = session_id.as_bytes();
    let epoch = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    epoch.max(1)
}

/// The peer's report on our frames as sender feedback. The report's own
/// order and bounds were checked when the link read it. RTT is measured
/// locally and the session adds this link's send pressure.
fn feedback(report: VoiceLinkReceiverReport, transport_epoch: u32, rtt_ms: u16) -> ReceiverReport {
    ReceiverReport {
        transport_epoch,
        highest_sequence: report.highest_sequence,
        received_frames: report.received_frames,
        lost_frames: report.lost_frames,
        late_frames: report.late_frames,
        jitter_ms: u16::try_from(report.jitter_us.div_ceil(1_000))
            .unwrap_or(u16::MAX)
            .min(hub_audio::RECEIVER_REPORT_MAX_JITTER_MS),
        queue_frames: u8::try_from(report.queue_depth_frames).unwrap_or(u8::MAX),
        send_pressure_drops: 0,
        rtt_ms,
        interval_ms: report.interval_ms,
    }
}

/// The link's tasks: its control writer, control reader, media reader and
/// heartbeats, each reporting to `events` under `id` and ending at the first
/// failure, plus a path watcher that only logs each change and never ends.
/// The reader hands screen share controls to `stream_inbox`, and forward
/// attachment controls to `forward_inbox`.
fn spawn_space_link_tasks(
    id: VoiceLinkId,
    link: Arc<VoiceLink>,
    transport_epoch: u32,
    events: mpsc::Sender<LinkEvent>,
    stream_inbox: Option<StreamInbox>,
    forward_inbox: super::ForwardControlInbox,
) -> (mpsc::Sender<SpaceControl>, LinkTasks) {
    let (control_tx, mut control_rx) = mpsc::channel(CONTROL_OUTGOING_CAPACITY);
    let writer = {
        let (link, events) = (Arc::clone(&link), events.clone());
        tokio::spawn(async move {
            while let Some(message) = control_rx.recv().await {
                let sent = match message {
                    SpaceControl::Grant(grant) => link.send_media_key_grant(grant).await,
                    SpaceControl::Report(report) => link.send_receiver_report(report).await,
                    SpaceControl::Soundboard(play) => link.send_soundboard(play).await,
                };
                if let Err(error) = sent {
                    report_failure(&events, id, &link, error).await;
                    return;
                }
            }
        })
    };
    let reader = {
        let (link, events) = (Arc::clone(&link), events.clone());
        tokio::spawn(async move {
            let now = tokio::time::Instant::now();
            let mut forward_admission = super::ForwardAdmission::new(now);
            let mut report_admission =
                super::ForwardAdmission::with_burst(now, super::RECEIVER_REPORT_BURST);
            let mut stream_admission =
                super::ForwardAdmission::with_burst(now, super::STREAM_CONTROL_BURST);
            loop {
                let kind = match link.recv_control().await {
                    // Each grant costs the voice session a signature check
                    // and a key decapsulation: it shares the stream-control
                    // budget, so a flood of grants closes only this link.
                    Ok(VoiceLinkControl::MediaKeyGrant(grant)) => {
                        if !stream_admission.admit(tokio::time::Instant::now()) {
                            link.close(hub_core::voice_link::VoiceLinkCloseReason::DONE)
                                .await;
                            return;
                        }
                        LinkEventKind::MediaKeyGrant(grant)
                    }
                    Ok(VoiceLinkControl::ReceiverReport(report)) => {
                        if !report_admission.admit(tokio::time::Instant::now()) {
                            // A report flood closes only this link (code review P5 #6).
                            link.close(hub_core::voice_link::VoiceLinkCloseReason::DONE)
                                .await;
                            return;
                        }
                        // Sample on the control task, not in playout. The
                        // sample survives a subsequent loss of all paths.
                        let rtt_ms = selected_rtt_ms(link.stats().rtt);
                        LinkEventKind::Feedback(feedback(report, transport_epoch, rtt_ms))
                    }
                    Ok(VoiceLinkControl::Heartbeat) => continue,
                    Ok(VoiceLinkControl::Stream(control)) => {
                        if !stream_admission.admit(tokio::time::Instant::now()) {
                            link.close(hub_core::voice_link::VoiceLinkCloseReason::DONE)
                                .await;
                            return;
                        }
                        if let Some(inbox) = &stream_inbox {
                            inbox.deliver(control);
                        }
                        continue;
                    }
                    Ok(VoiceLinkControl::VideoKey(grant)) => {
                        if !stream_admission.admit(tokio::time::Instant::now()) {
                            link.close(hub_core::voice_link::VoiceLinkCloseReason::DONE)
                                .await;
                            return;
                        }
                        if let Some(inbox) = &stream_inbox {
                            inbox.deliver_video_key(grant);
                        }
                        continue;
                    }
                    Ok(VoiceLinkControl::Forward(control)) => {
                        if !forward_admission.admit(tokio::time::Instant::now())
                            || !forward_inbox.deliver(ForwardInbound { link: id, control })
                        {
                            // A flood or overflow closes only this authenticated link.
                            // The manager never waits for its control write/close.
                            link.close(hub_core::voice_link::VoiceLinkCloseReason::DONE)
                                .await;
                            return;
                        }
                        continue;
                    }
                    Ok(VoiceLinkControl::Unsupported { tag }) => {
                        tracing::debug!(tag, "space voice link: the peer knows no such control");
                        continue;
                    }
                    // A soundboard play goes to the voice session, which checks
                    // it. It shares the stream-control budget, so a flood of
                    // valid plays closes only this link.
                    Ok(VoiceLinkControl::Soundboard(play)) => {
                        if !stream_admission.admit(tokio::time::Instant::now()) {
                            link.close(hub_core::voice_link::VoiceLinkCloseReason::DONE)
                                .await;
                            return;
                        }
                        LinkEventKind::Soundboard(play)
                    }
                    Err(error) => {
                        report_failure(&events, id, &link, error).await;
                        return;
                    }
                };
                if events.send(LinkEvent { link: id, kind }).await.is_err() {
                    return;
                }
            }
        })
    };
    let datagrams = {
        let (link, events) = (Arc::clone(&link), events.clone());
        tokio::spawn(async move {
            loop {
                let kind = match link.recv_media().await {
                    Ok(envelope) => LinkEventKind::Media(envelope),
                    Err(error) => {
                        report_failure(&events, id, &link, error).await;
                        return;
                    }
                };
                if events.send(LinkEvent { link: id, kind }).await.is_err() {
                    return;
                }
            }
        })
    };
    let heartbeats = {
        let (link, events) = (Arc::clone(&link), events.clone());
        tokio::spawn(async move {
            let error = link.run_heartbeats().await;
            report_failure(&events, id, &link, error).await;
        })
    };
    let path = {
        let link = Arc::clone(&link);
        tokio::spawn(async move {
            let mut changes = link.path_changes();
            while changes.changed().await.is_ok() {
                let path = *changes.borrow();
                tracing::debug!(?path, "space voice link: path changed");
            }
        })
    };
    (
        control_tx,
        LinkTasks(vec![writer, reader, datagrams, heartbeats, path]),
    )
}

async fn report_failure(
    events: &mpsc::Sender<LinkEvent>,
    id: VoiceLinkId,
    link: &VoiceLink,
    error: VoiceLinkError,
) {
    link.note_failure(&error);
    let kind = LinkEventKind::Failed(error.into());
    let _ = events.send(LinkEvent { link: id, kind }).await;
}
