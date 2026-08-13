use std::time::Duration;

use hub_audio::{
    DecodedPlayout, JitterPush, LiveMediaEngine, LiveMediaEngineError, MediaBinding,
    MediaDatagramError, PlayoutSource, ReceiverReport, decode_media_datagram,
    encode_media_datagram,
};
use hub_core::{
    audio_session::{AudioReceiverReport, AudioSessionParameters, AudioSessionShapeError},
    wire::WireVersion,
};
use hub_net::{
    FrameIoError, HubBiStream, HubRecvStream, HubSendStream, HubTransportPath,
    live_audio::LiveAudioSession, read_wire_body, write_wire_body,
};
use iroh::endpoint::{ConnectionError, SendDatagramError, VarInt};
use tokio::{
    sync::mpsc,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at, sleep, sleep_until},
};

use super::{
    AudioAuthorityError, AudioPlayoutFrame, HubAudioAuthority, LiveAudioMediaIo, runtime_time_ms,
};

const CONTROL_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const AUTHORITY_REVALIDATE_INTERVAL: Duration = Duration::from_secs(5);
const USEFUL_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const CONTROL_EVENT_CAPACITY: usize = 4;
const REPORT_QUEUE_CAPACITY: usize = 2;
const NORMAL_CLOSE_CODE: u32 = 0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveAudioSessionEnd {
    LocalStop,
    Idle,
    Deadline,
    AuthorityChanged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LiveAudioSessionReport {
    pub end: LiveAudioSessionEnd,
    pub path: HubTransportPath,
    pub duration_ms: u64,
    pub sent_frames: u64,
    pub playout_frames: u64,
    pub packet_frames: u64,
    pub fec_frames: u64,
    pub plc_frames: u64,
    pub received_frames: u64,
    pub lost_frames: u64,
    pub late_frames: u64,
    pub max_jitter_ms: u16,
    pub max_queue_frames: u16,
    pub send_pressure_drops: u64,
    pub final_rtt_ms: u16,
}

pub async fn run_live_audio_session(
    mut session: LiveAudioSession<HubAudioAuthority>,
    media: LiveAudioMediaIo,
) -> Result<LiveAudioSessionReport, LiveAudioTransportError> {
    let parameters = session
        .transcript()
        .hello_transcript
        .initiator_hello
        .parameters;
    let remaining = remaining_session_time(parameters)?;
    session.authorization().revalidate()?;
    let binding = MediaBinding {
        session_id: *parameters.context.session_id.as_bytes(),
        transport_epoch: parameters.transport_epoch,
    };
    let mut engine = LiveMediaEngine::new(
        binding,
        parameters.selected_bitrate_bps,
        parameters.context.min_bitrate_bps,
        parameters.context.max_bitrate_bps,
    )?;
    let control = session
        .take_control()
        .ok_or(LiveAudioTransportError::MissingControl)?;
    let (report_tx, mut control_events, tasks) = spawn_control_tasks(control, remaining);

    let started = Instant::now();
    let frame_interval = Duration::from_millis(hub_audio::FRAME_DURATION_MS.into());
    let report_interval = Duration::from_millis(hub_audio::RECEIVER_REPORT_INTERVAL_MS.into());
    let mut playout_tick = interval_at(started + frame_interval, frame_interval);
    let mut report_tick = interval_at(started + report_interval, report_interval);
    let mut authority_tick = interval_at(
        started + AUTHORITY_REVALIDATE_INTERVAL,
        AUTHORITY_REVALIDATE_INTERVAL,
    );
    playout_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    report_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    authority_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let deadline = sleep(remaining);
    tokio::pin!(deadline);
    let useful_idle_deadline = sleep_until(started + USEFUL_IDLE_TIMEOUT);
    tokio::pin!(useful_idle_deadline);

    let mut report_sequence = 1_u64;
    let mut last_peer_report_sequence = 0_u64;
    let mut send_pressure_drops = 0_u16;
    let mut muted_since_validation = media.is_muted();
    let mut metrics = LiveAudioSessionMetrics::default();

    let result = loop {
        tokio::select! {
            biased;
            _ = media.stop_token().cancelled() => break Ok(LiveAudioSessionEnd::LocalStop),
            _ = &mut deadline => break Ok(LiveAudioSessionEnd::Deadline),
            _ = &mut useful_idle_deadline => break Ok(LiveAudioSessionEnd::Idle),
            _ = authority_tick.tick() => {
                match session.authorization().revalidate() {
                    Ok(()) => {}
                    Err(AudioAuthorityError::Changed) => {
                        break Ok(LiveAudioSessionEnd::AuthorityChanged);
                    }
                    Err(error) => break Err(error.into()),
                }
            }
            (capture, dropped_stale) = media.next_capture() => {
                if media.stop_token().is_cancelled() {
                    break Ok(LiveAudioSessionEnd::LocalStop);
                }
                if media.is_muted() {
                    muted_since_validation = true;
                    media.clear_capture();
                    continue;
                }
                if muted_since_validation {
                    match session.authorization().revalidate() {
                        Ok(()) => muted_since_validation = false,
                        Err(AudioAuthorityError::Changed) => {
                            break Ok(LiveAudioSessionEnd::AuthorityChanged);
                        }
                        Err(error) => break Err(error.into()),
                    }
                }
                let (pcm, capture_timestamp_us, discontinuous) = capture.into_parts();
                let frame = engine.encode_capture(
                    &pcm,
                    capture_timestamp_us,
                    discontinuous || dropped_stale,
                )?;
                let datagram = encode_media_datagram(&frame)?;
                let Some(_transmit_permit) = media.transmit_permit() else {
                    muted_since_validation = media.is_muted();
                    continue;
                };
                let max_datagram = session
                    .connection()
                    .max_datagram_size()
                    .ok_or(LiveAudioTransportError::DatagramsUnavailable)?;
                if datagram.len() > max_datagram {
                    break Err(LiveAudioTransportError::DatagramTooLarge {
                        actual: datagram.len(),
                        maximum: max_datagram,
                    });
                }
                if session.connection().datagram_send_buffer_space() < datagram.len() {
                    send_pressure_drops = send_pressure_drops
                        .saturating_add(1)
                        .min(hub_audio::RECEIVER_REPORT_MAX_FRAMES);
                    metrics.observe_send_pressure_drop();
                }
                session.connection().send_datagram(datagram)?;
                metrics.observe_sent_frame();
            }
            datagram = session.connection().read_datagram() => {
                let datagram = datagram.map_err(LiveAudioTransportError::DatagramRead)?;
                let frame = decode_media_datagram(&datagram, binding)?;
                let push = engine.ingest(frame, elapsed_us(started))?;
                if useful_media_activity(push) {
                    useful_idle_deadline
                        .as_mut()
                        .reset(Instant::now() + USEFUL_IDLE_TIMEOUT);
                }
            }
            _ = playout_tick.tick() => {
                if let DecodedPlayout::Frame { sequence, pcm, source } = engine.playout()? {
                    metrics.observe_playout(source);
                    let _ = media.push_playout(AudioPlayoutFrame::new(sequence, pcm, source));
                }
            }
            _ = report_tick.tick() => {
                if let Some(report) = engine.take_receiver_report(0, 0) {
                    metrics.observe_receiver_report(report);
                    let wire = wire_report(report_sequence, parameters, report);
                    wire.validate_exact(parameters)?;
                    report_tx
                        .try_send(wire)
                        .map_err(|_| LiveAudioTransportError::ControlBackpressure)?;
                    report_sequence = report_sequence
                        .checked_add(1)
                        .ok_or(LiveAudioTransportError::ReportSequenceExhausted)?;
                }
            }
            event = control_events.recv() => {
                match event.ok_or(LiveAudioTransportError::ControlClosed)? {
                    ControlEvent::Report(report) => {
                        report.validate_exact(parameters)?;
                        if report.report_sequence <= last_peer_report_sequence {
                            break Err(LiveAudioTransportError::StaleReceiverReport);
                        }
                        let feedback = engine_report(
                            report,
                            send_pressure_drops,
                            selected_rtt_ms(session.connection().selected_rtt()),
                        );
                        engine.apply_receiver_report(feedback)?;
                        send_pressure_drops = 0;
                        last_peer_report_sequence = report.report_sequence;
                        useful_idle_deadline
                            .as_mut()
                            .reset(Instant::now() + USEFUL_IDLE_TIMEOUT);
                    }
                    ControlEvent::Failed(error) => break Err(error.into()),
                }
            }
        }
    };

    if let Some(report) = engine.take_receiver_report(0, 0) {
        metrics.observe_receiver_report(report);
    }
    let result = result.map(|end| LiveAudioSessionReport {
        end,
        path: session.connection().selected_transport().path,
        duration_ms: duration_ms(started.elapsed()),
        sent_frames: metrics.sent_frames,
        playout_frames: metrics.playout_frames,
        packet_frames: metrics.packet_frames,
        fec_frames: metrics.fec_frames,
        plc_frames: metrics.plc_frames,
        received_frames: metrics.received_frames,
        lost_frames: metrics.lost_frames,
        late_frames: metrics.late_frames,
        max_jitter_ms: metrics.max_jitter_ms,
        max_queue_frames: metrics.max_queue_frames,
        send_pressure_drops: metrics.send_pressure_drops,
        final_rtt_ms: selected_rtt_ms(session.connection().selected_rtt()),
    });

    media.clear_capture();
    media.stop_token().cancel();
    tasks.abort();
    session.connection().close(
        VarInt::from_u32(NORMAL_CLOSE_CODE),
        b"live audio session ended",
    );
    result
}

fn useful_media_activity(push: JitterPush) -> bool {
    match push {
        JitterPush::Queued | JitterPush::QueuedAfterDropping { .. } => true,
        JitterPush::Duplicate | JitterPush::Replay | JitterPush::Late | JitterPush::Overflow => {
            false
        }
    }
}

#[derive(Default)]
struct LiveAudioSessionMetrics {
    sent_frames: u64,
    playout_frames: u64,
    packet_frames: u64,
    fec_frames: u64,
    plc_frames: u64,
    received_frames: u64,
    lost_frames: u64,
    late_frames: u64,
    max_jitter_ms: u16,
    max_queue_frames: u16,
    send_pressure_drops: u64,
}

impl LiveAudioSessionMetrics {
    fn observe_sent_frame(&mut self) {
        self.sent_frames = self.sent_frames.saturating_add(1);
    }

    fn observe_playout(&mut self, source: PlayoutSource) {
        self.playout_frames = self.playout_frames.saturating_add(1);
        let source_frames = match source {
            PlayoutSource::Packet => &mut self.packet_frames,
            PlayoutSource::ForwardErrorCorrection => &mut self.fec_frames,
            PlayoutSource::PacketLossConcealment => &mut self.plc_frames,
        };
        *source_frames = source_frames.saturating_add(1);
    }

    fn observe_receiver_report(&mut self, report: ReceiverReport) {
        self.received_frames = self
            .received_frames
            .saturating_add(u64::from(report.received_frames));
        self.lost_frames = self
            .lost_frames
            .saturating_add(u64::from(report.lost_frames));
        self.late_frames = self
            .late_frames
            .saturating_add(u64::from(report.late_frames));
        self.max_jitter_ms = self.max_jitter_ms.max(report.jitter_ms);
        self.max_queue_frames = self.max_queue_frames.max(u16::from(report.queue_frames));
    }

    fn observe_send_pressure_drop(&mut self) {
        self.send_pressure_drops = self.send_pressure_drops.saturating_add(1);
    }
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

fn selected_rtt_ms(rtt: Option<Duration>) -> u16 {
    rtt.map(|duration| u16::try_from(duration.as_millis()).unwrap_or(u16::MAX))
        .unwrap_or(0)
        .min(hub_audio::RECEIVER_REPORT_MAX_RTT_MS)
}

fn elapsed_us(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros())
        .unwrap_or(u64::MAX)
        .saturating_add(1)
}

fn duration_ms(duration: Duration) -> u64 {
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

fn spawn_control_tasks(
    control: HubBiStream,
    read_timeout: Duration,
) -> (
    mpsc::Sender<AudioReceiverReport>,
    mpsc::Receiver<ControlEvent>,
    ControlTasks,
) {
    let (mut send, mut receive) = control.into_parts();
    let (report_tx, report_rx) = mpsc::channel(REPORT_QUEUE_CAPACITY);
    let (event_tx, event_rx) = mpsc::channel(CONTROL_EVENT_CAPACITY);
    let reader_events = event_tx.clone();
    let reader = tokio::spawn(async move {
        run_control_reader(&mut receive, read_timeout, reader_events).await;
    });
    let writer = tokio::spawn(async move {
        run_control_writer(&mut send, report_rx, event_tx).await;
    });
    (report_tx, event_rx, ControlTasks(vec![reader, writer]))
}

async fn run_control_reader(
    receive: &mut HubRecvStream,
    read_timeout: Duration,
    events: mpsc::Sender<ControlEvent>,
) {
    loop {
        let event = match read_wire_body(receive.recv_mut(), read_timeout).await {
            Ok(report) => ControlEvent::Report(report),
            Err(error) => ControlEvent::Failed(error),
        };
        let failed = matches!(event, ControlEvent::Failed(_));
        if events.send(event).await.is_err() || failed {
            return;
        }
    }
}

async fn run_control_writer(
    send: &mut HubSendStream,
    mut reports: mpsc::Receiver<AudioReceiverReport>,
    events: mpsc::Sender<ControlEvent>,
) {
    while let Some(report) = reports.recv().await {
        if let Err(error) = write_wire_body(send.send_mut(), &report, CONTROL_WRITE_TIMEOUT).await {
            let _ = events.send(ControlEvent::Failed(error)).await;
            return;
        }
    }
}

enum ControlEvent {
    Report(AudioReceiverReport),
    Failed(FrameIoError),
}

struct ControlTasks(Vec<JoinHandle<()>>);

impl ControlTasks {
    fn abort(mut self) {
        for task in self.0.drain(..) {
            task.abort();
        }
    }
}

impl Drop for ControlTasks {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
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
    #[error("live-audio receiver report sequence is stale")]
    StaleReceiverReport,
    #[error("live-audio receiver report sequence exhausted")]
    ReportSequenceExhausted,
    #[error(transparent)]
    Authority(#[from] AudioAuthorityError),
    #[error(transparent)]
    Runtime(#[from] super::AudioRuntimeError),
    #[error(transparent)]
    Media(#[from] LiveMediaEngineError),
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
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod useful_idle_tests {
    use super::*;
    use tokio::time::advance;

    #[test]
    fn only_playout_candidates_are_useful_media_activity() {
        assert!(useful_media_activity(JitterPush::Queued));
        assert!(useful_media_activity(JitterPush::QueuedAfterDropping {
            sequence: 17,
        }));
        for push in [
            JitterPush::Duplicate,
            JitterPush::Replay,
            JitterPush::Late,
            JitterPush::Overflow,
        ] {
            assert!(!useful_media_activity(push));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn rejected_media_trickle_does_not_extend_useful_idle() {
        let started = Instant::now();
        let deadline = sleep_until(started + USEFUL_IDLE_TIMEOUT);
        tokio::pin!(deadline);

        for push in [
            JitterPush::Duplicate,
            JitterPush::Replay,
            JitterPush::Late,
            JitterPush::Overflow,
        ] {
            advance(Duration::from_secs(2)).await;
            if useful_media_activity(push) {
                deadline
                    .as_mut()
                    .reset(Instant::now() + USEFUL_IDLE_TIMEOUT);
            }
        }
        advance(Duration::from_secs(2)).await;
        deadline.await;

        assert_eq!(started.elapsed(), USEFUL_IDLE_TIMEOUT);
    }
}
