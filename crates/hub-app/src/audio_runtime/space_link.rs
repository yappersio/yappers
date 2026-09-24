//! One Space voice link (plan slice V5b, ADR 0055 owner decisions 43, 48
//! and 50) as a link of a voice session, beside the DIRECT call's
//! [`super::transport::DirectLink`].
//!
//! The link's media cipher is bound to its media session id (derived from
//! its transcript) and to the room and voice channel its hellos name. Our
//! grant goes out on the link's control frames as the link joins, the
//! peer's is installed as it arrives (the link has already checked that it
//! keys exactly the peer's direction), and both rotate on the session's
//! 60-second tick. Receiver reports go out every report interval with a
//! bitrate hint; heartbeats keep the link alive. Media moves as the link's
//! datagrams and never crosses a relay: a frame sealed while the path is not
//! direct is withheld, which never ends the link, and a link that goes
//! [`hub_core::limits::VOICE_LINK_DIRECT_PATH_GRACE_MS`] without a direct path
//! is closed `NO_DIRECT_PATH` by this side.
//!
//! A frame from a peer whose current voice standing is Listen is dropped
//! before it is opened, so it never reaches the jitter buffer; who speaks is
//! read from the Space state by whoever added the link, never from the peer.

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
    ids::{AudioSessionId, DeviceId},
    limits::{AUDIO_JITTER_BUFFER_FRAMES, AUDIO_RECEIVER_REPORT_JITTER_US},
    voice_link::{VoiceLinkCloseReason, VoiceLinkReceiverReport},
    wire::{AudioCodecProfile, X25519PublicKey},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{
    HubTransportPath,
    voice_link::{VoiceLink, VoiceLinkControl, VoiceLinkError},
};
use tokio::{sync::mpsc, time::Instant};

use super::{
    AudioMediaCipher, AudioMediaCipherError, LiveAudioSessionEnd, LiveAudioSessionReport,
    LiveAudioTransportError, MediaPeer, MediaScope, runtime_time_ms,
    transport::{LinkEvent, LinkEventKind, LinkTasks, duration_ms},
    voice_engine::LinkReceiveMetrics,
};

const CONTROL_OUTGOING_CAPACITY: usize = 4;

/// What a Space voice link joins a voice session with: the open link, this
/// device's keys, the peer device's encryption key from its account's
/// current manifest, whether the peer may speak now, and where to report
/// how the link ends.
pub(crate) struct SpaceLinkSetup {
    pub(crate) link: Arc<VoiceLink>,
    pub(crate) local_device: Arc<DeviceKeyBundle>,
    pub(crate) peer_encryption_public_key: X25519PublicKey,
    /// The peer's current voice standing is Speak; kept current by whoever
    /// added the link.
    pub(crate) peer_speaks: Arc<AtomicBool>,
    pub(crate) ended: mpsc::UnboundedSender<SpaceLinkEnded>,
}

/// A Space voice link left its voice session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SpaceLinkEnded {
    pub(crate) link: VoiceLinkId,
    pub(crate) end: SpaceLinkEnd,
}

/// How a Space voice link left its voice session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpaceLinkEnd {
    /// It was removed, or the session stopped.
    Removed,
    /// It had no direct path: either side closed it `NO_DIRECT_PATH`, or it
    /// ended some other way while its path was not direct and it could
    /// carry no media anyway.
    NoDirectPath,
    /// It failed on a direct path: a heartbeat timeout, a transport or
    /// protocol failure, or the peer closed it.
    Failed,
}

/// What the link's writer task sends on the control stream.
enum SpaceControl {
    Grant(SignedMediaKeyGrant),
    Report(VoiceLinkReceiverReport),
}

/// One Space voice link as a link of a voice session (see the module doc).
pub(super) struct SpaceLink {
    link: Arc<VoiceLink>,
    binding: MediaBinding,
    cipher: AudioMediaCipher,
    control_tx: mpsc::Sender<SpaceControl>,
    tasks: LinkTasks,
    peer_speaks: Arc<AtomicBool>,
    ended: mpsc::UnboundedSender<SpaceLinkEnded>,
    id: VoiceLinkId,
    started: Instant,
    report_sequence: u64,
    sent_frames: u64,
}

impl SpaceLink {
    /// Checks that the link is `local_device`'s, mints its first media key
    /// grant under the link's media session, room and voice channel, and
    /// starts its tasks, which report to `events` under `id`.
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
            peer_speaks,
            ended,
        } = setup;
        let local = *link.local_hello();
        let peer = *link.peer_hello();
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
        let (control_tx, tasks) =
            spawn_space_link_tasks(id, Arc::clone(&link), binding.transport_epoch, events);
        control_tx
            .try_send(SpaceControl::Grant(local_grant))
            .map_err(|_| LiveAudioTransportError::ControlBackpressure)?;
        Ok(Self {
            link,
            binding,
            cipher,
            control_tx,
            tasks,
            peer_speaks,
            ended,
            id,
            started: Instant::now(),
            report_sequence: 1,
            sent_frames: 0,
        })
    }

    pub(super) const fn binding(&self) -> MediaBinding {
        self.binding
    }

    /// Seals one frame under this link's key and sends it, only while the
    /// path is direct: on any other path the frame is withheld, and the link
    /// goes on.
    pub(super) fn send_media(
        &mut self,
        frame: &MediaDatagram,
        now_ms: u64,
    ) -> Result<(), LiveAudioTransportError> {
        if self.link.path() != HubTransportPath::Direct {
            return Ok(());
        }
        let plaintext = encode_media_datagram(frame)?;
        let envelope = self.cipher.seal_frame(&plaintext, now_ms)?;
        match self.link.send_media(&envelope) {
            Ok(()) => {
                self.sent_frames = self.sent_frames.saturating_add(1);
                Ok(())
            }
            // The path stopped being direct since it was read.
            Err(VoiceLinkError::NoDirectPath) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Opens one frame from the peer. `None` for a peer that may only
    /// listen, a duplicate, a frame reordered too far, one under an unknown
    /// key epoch or a forgery: it never reaches the jitter buffer or decoder.
    pub(super) fn open_media(
        &mut self,
        envelope: &EncryptedMediaDatagram,
        now_ms: u64,
    ) -> Result<Option<MediaDatagram>, LiveAudioTransportError> {
        if !self.peer_speaks.load(Ordering::Acquire) {
            return Ok(None);
        }
        let Ok(plaintext) = self.cipher.open_frame(envelope, now_ms) else {
            return Ok(None);
        };
        Ok(Some(decode_media_datagram(&plaintext, self.binding)?))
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
                let _ = self.control_tx.try_send(SpaceControl::Grant(grant));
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
            received_frames: receive.received_frames,
            lost_frames: receive.lost_frames,
            late_frames: receive.late_frames,
            max_jitter_ms: receive.max_jitter_ms,
            max_queue_frames: receive.max_queue_frames,
            send_pressure_drops: 0,
            final_rtt_ms: 0,
        };
        self.close(SpaceLinkEnd::Removed);
        report
    }

    /// Closes the link after `error` ended it.
    pub(super) fn fail(self, error: &LiveAudioTransportError) {
        let no_direct_path = match error {
            LiveAudioTransportError::VoiceLink(VoiceLinkError::NoDirectPath) => true,
            LiveAudioTransportError::VoiceLink(VoiceLinkError::ClosedByPeer { reason, .. }) => {
                *reason == VoiceLinkCloseReason::NO_DIRECT_PATH
            }
            // Whichever side's close arrived first, a link without a direct
            // path ends for the lack of one.
            _ => self.link.path() != HubTransportPath::Direct,
        };
        let end = if no_direct_path {
            SpaceLinkEnd::NoDirectPath
        } else {
            SpaceLinkEnd::Failed
        };
        self.close(end);
    }

    /// Stops the link's tasks, closes it `DONE` -- a no-op when it is closed
    /// already -- and reports how it ended to whoever added it.
    pub(super) fn close(self, end: SpaceLinkEnd) {
        self.tasks.abort();
        let link = self.link;
        tokio::spawn(async move {
            link.close(VoiceLinkCloseReason::DONE).await;
        });
        let _ = self.ended.send(SpaceLinkEnded { link: self.id, end });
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
/// order and bounds were checked when the link read it; send pressure and
/// round-trip time are not observed on a voice link.
fn feedback(report: VoiceLinkReceiverReport, transport_epoch: u32) -> ReceiverReport {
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
        rtt_ms: 0,
        interval_ms: report.interval_ms,
    }
}

/// The link's tasks: its control writer, control reader, media reader,
/// heartbeats and the watch on its path, each reporting to `events` under
/// `id` and ending at the first failure.
fn spawn_space_link_tasks(
    id: VoiceLinkId,
    link: Arc<VoiceLink>,
    transport_epoch: u32,
    events: mpsc::Sender<LinkEvent>,
) -> (mpsc::Sender<SpaceControl>, LinkTasks) {
    let (control_tx, mut control_rx) = mpsc::channel(CONTROL_OUTGOING_CAPACITY);
    let writer = {
        let (link, events) = (Arc::clone(&link), events.clone());
        tokio::spawn(async move {
            while let Some(message) = control_rx.recv().await {
                let sent = match message {
                    SpaceControl::Grant(grant) => link.send_media_key_grant(grant).await,
                    SpaceControl::Report(report) => link.send_receiver_report(report).await,
                };
                if let Err(error) = sent {
                    report_failure(&events, id, error).await;
                    return;
                }
            }
        })
    };
    let reader = {
        let (link, events) = (Arc::clone(&link), events.clone());
        tokio::spawn(async move {
            loop {
                let kind = match link.recv_control().await {
                    Ok(VoiceLinkControl::MediaKeyGrant(grant)) => {
                        LinkEventKind::MediaKeyGrant(grant)
                    }
                    Ok(VoiceLinkControl::ReceiverReport(report)) => {
                        LinkEventKind::Feedback(feedback(report, transport_epoch))
                    }
                    Ok(VoiceLinkControl::Heartbeat) => continue,
                    Err(error) => {
                        report_failure(&events, id, error).await;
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
                        report_failure(&events, id, error).await;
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
            report_failure(&events, id, error).await;
        })
    };
    let path = tokio::spawn(async move {
        link.no_direct_path().await;
        link.close(VoiceLinkCloseReason::NO_DIRECT_PATH).await;
        report_failure(&events, id, VoiceLinkError::NoDirectPath).await;
    });
    (
        control_tx,
        LinkTasks(vec![writer, reader, datagrams, heartbeats, path]),
    )
}

async fn report_failure(events: &mpsc::Sender<LinkEvent>, id: VoiceLinkId, error: VoiceLinkError) {
    let kind = LinkEventKind::Failed(error.into());
    let _ = events.send(LinkEvent { link: id, kind }).await;
}
