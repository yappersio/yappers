//! Controlled local writers, not a real network or a delivery acknowledgement.
use super::super::{
    sender::{LaneKey, LinkMux, UploadSnapshot},
    upload_estimate::{UploadBinding, UploadEstimate, UploadSampler},
};
use super::*;
use hub_core::video_media::StreamReport;
use std::sync::atomic::AtomicU32;
use tokio::time::{Sleep, advance, sleep_until};

#[derive(Clone, Copy)]
enum WriterMode {
    Paced(u64),
    SuccessfulDiscard,
    Failed,
    Blocked,
}

struct WriterState {
    mode: WriterMode,
    next: Instant,
    accepted_bytes: u64,
    resets: u64,
    /// Every priority a frame's stream was raised to.
    priorities: Vec<i32>,
}

struct ControlledCarrier {
    peer: CarrierPeer,
    session: AudioSessionId,
    state: Arc<Mutex<WriterState>>,
}

impl StreamCarrier for ControlledCarrier {
    fn peer(&self) -> CarrierPeer {
        self.peer
    }
    fn video_session_id(&self) -> AudioSessionId {
        self.session
    }
    fn send_control(&self, _control: StreamControl) -> CarrierFuture<'_, Result<(), CarrierError>> {
        Box::pin(async { Ok(()) })
    }
    fn send_video_key(
        &self,
        _grant: hub_core::audio_media::SignedMediaKeyGrant,
    ) -> CarrierFuture<'_, Result<(), CarrierError>> {
        Box::pin(async { Ok(()) })
    }
    fn open_frame_stream(
        &self,
        _lane: FrameLane,
    ) -> CarrierFuture<'_, Result<VideoSendStream, CarrierError>> {
        Box::pin(async move {
            if matches!(lock(&self.state).mode, WriterMode::Blocked) {
                return std::future::pending().await;
            }
            Ok(Box::new(ControlledWrite {
                state: Arc::clone(&self.state),
                pending: None,
            }) as VideoSendStream)
        })
    }
    fn accept_frame_stream(&self) -> CarrierFuture<'_, Result<ScopedRecvStream, CarrierError>> {
        Box::pin(std::future::pending())
    }
    fn stats(&self) -> VoiceLinkStats {
        // Direct/Memory zero QUIC counters mean unavailable, not zero capacity.
        VoiceLinkStats {
            path: HubTransportPath::Direct,
            rtt: None,
            congestion_window_bytes: None,
            lost_packets: 0,
            sent_bytes: 0,
        }
    }
}

struct ControlledWrite {
    state: Arc<Mutex<WriterState>>,
    pending: Option<(usize, Pin<Box<Sleep>>)>,
}
impl AsyncWrite for ControlledWrite {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        use std::future::Future;
        let this = self.get_mut();
        if this.pending.is_none() {
            let mut state = lock(&this.state);
            match state.mode {
                WriterMode::Failed => return Poll::Ready(Err(broken_pipe())),
                WriterMode::Blocked => return Poll::Pending,
                WriterMode::SuccessfulDiscard => {
                    state.accepted_bytes += u64::try_from(buf.len()).expect("bounded frame");
                    return Poll::Ready(Ok(buf.len()));
                }
                WriterMode::Paced(bps) => {
                    let bytes = buf.len().min(16 * 1024);
                    let nanos = u64::try_from(
                        (bytes as u128 * 8_000_000_000).div_ceil(u128::from(bps.max(1))),
                    )
                    .expect("bounded writer duration");
                    let deadline = state.next.max(Instant::now()) + Duration::from_nanos(nanos);
                    state.next = deadline;
                    this.pending = Some((bytes, Box::pin(sleep_until(deadline))));
                }
            }
        }
        let (bytes, timer) = this.pending.as_mut().expect("paced reservation");
        if timer.as_mut().poll(cx).is_pending() {
            return Poll::Pending;
        }
        let written = *bytes;
        this.pending = None;
        lock(&this.state).accepted_bytes += u64::try_from(written).expect("bounded chunk");
        Poll::Ready(Ok(written))
    }
    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
impl VideoSend for ControlledWrite {
    fn reset(&mut self) {
        lock(&self.state).resets += 1;
    }
    fn set_priority(&mut self, priority: i32) {
        lock(&self.state).priorities.push(priority);
    }
}

struct SenderFixture {
    signer: RawPeer,
    carrier: Arc<ControlledCarrier>,
    sender: LinkMux,
    _controls: mpsc::Receiver<hub_core::audio_media::SignedMediaKeyGrant>,
}
impl SenderFixture {
    fn new(mode: WriterMode) -> Self {
        let signer = RawPeer::new(0);
        let receiver = RawPeer::new(1);
        let carrier = Arc::new(ControlledCarrier {
            peer: carrier_peer(receiver.peer, &receiver.device),
            session: AudioSessionId::from_bytes([0x68; 16]),
            state: Arc::new(Mutex::new(WriterState {
                mode,
                next: Instant::now(),
                accepted_bytes: 0,
                resets: 0,
                priorities: Vec::new(),
            })),
        });
        let keys = LinkKeys {
            local_device: Arc::clone(&signer.device),
            local_account_id: signer.peer.account_id,
            peer: carrier.peer,
            session_id: carrier.session,
            room_id: ROOM,
            channel_id: CHANNEL,
        };
        let (sealer, _) =
            VideoSealer::new(keys, 1, runtime_time_ms().expect("clock")).expect("video key");
        let (controls, receiver) = mpsc::channel(8);
        let transport: Arc<dyn StreamCarrier> = carrier.clone();
        let sender = LinkMux::spawn(transport, sealer, Arc::new(AtomicU32::new(2)), controls);
        sender.set_paused(LaneKey::own(TrackKind::SCREEN, 0), false);
        Self {
            signer,
            carrier,
            sender,
            _controls: receiver,
        }
    }
    fn frame(&self, sequence: u64, keyframe: bool) -> Arc<ShareFrame> {
        Arc::new(
            ShareFrame::sign(
                &self.signer.device,
                (ROOM, CHANNEL),
                TrackKind::SCREEN,
                7,
                0,
                0,
                sequence,
                if keyframe {
                    sequence
                } else {
                    sequence.saturating_sub(1)
                },
                EncodedVideoFrame {
                    track: TrackKind::SCREEN,
                    encoding: 0,
                    temporal: 0,
                    keyframe,
                    capture_timestamp_us: 1 + sequence * 40_000,
                    capture_unix_us: 0,
                    codec: AudioCodecProfile::H264_ANNEXB,
                    payload: vec![0x11; 12_500],
                },
            )
            .expect("signed frame"),
        )
    }
    fn binding(&self, snapshot: &UploadSnapshot) -> UploadBinding {
        UploadBinding {
            serial: 1,
            peer: self.carrier.peer.peer,
            session: self.carrier.session,
            sender: Arc::clone(&snapshot.sender),
            activity: Arc::clone(&snapshot.activity),
        }
    }
}

async fn settle() {
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
}

async fn offer_second(fixture: &SenderFixture, first: u64) {
    for sequence in first..first + 25 {
        fixture.sender.push(
            LaneKey::own(TrackKind::SCREEN, 0),
            &fixture.frame(sequence, sequence == 0),
            256 * 1024,
        );
        settle().await;
        // Let the distinct header and payload writes poll at their deadlines
        // within the same 40-ms frame period; no extra elapsed time or frames.
        for _ in 0..4 {
            advance(Duration::from_millis(10)).await;
            settle().await;
        }
    }
}

fn receiver_report(frames: u16, bytes: u32) -> StreamReport {
    StreamReport {
        generation: 7,
        encoding: 0,
        interval_ms: 1000,
        received_frames: frames,
        received_bytes: bytes,
        skipped_frames: 0,
        late_frames: 0,
        decoder_queue: 0,
        decoded_frames: 0,
        delay_ms: 0,
        frozen_ms: 0,
        ext: Default::default(),
    }
}

#[tokio::test(start_paused = true)]
async fn fast_local_writer_slowly_raises_utilized_admission_with_fresh_child_receipt_without_claiming_45m()
 {
    let fixture = SenderFixture::new(WriterMode::Paced(45_000_000));
    let start = Instant::now();
    let initial = fixture.sender.upload_snapshot(start);
    let mut sampler = UploadSampler::default();
    sampler.prime(fixture.binding(&initial), HubTransportPath::Direct, initial);
    let mut estimate = UploadEstimate::new(4_000_000, start);
    for second in 0..52 {
        offer_second(&fixture, second * 25).await;
        let snapshot = fixture.sender.upload_snapshot(Instant::now());
        assert_eq!(snapshot.counters.failures, 0, "sample second {second}");
        assert_eq!(snapshot.counters.congested_drops, 0);
        assert_eq!(snapshot.counters.stalls, 0);
        assert_eq!(snapshot.pending_video, 0);
        // Explicit child feedback is independently injected, never inferred from the successful sink.
        assert!(sampler.feedback(
            fixture.binding(&snapshot),
            receiver_report(25, 312_500),
            Instant::now()
        ));
        let window = sampler.sample(
            vec![(
                fixture.binding(&snapshot),
                HubTransportPath::Direct,
                snapshot,
            )],
            Instant::now(),
        );
        assert!(window.completed_bytes > 0);
        assert!(!window.backlog);
        estimate.record(window, Instant::now());
    }
    // 20% steps every five utilized seconds: 4 -> 4.8 -> 5.76 -> 6.912
    // Mbit/s, where 2.5 Mbit/s stops using 40% of it and growth stops.
    assert_eq!(estimate.admission_bps(), 6_912_000);
    assert_eq!(
        estimate.budget().children(2_500_000, 0, false),
        2,
        "one new provisional child beyond supported service"
    );
    assert_ne!(estimate.admission_bps(), 45_000_000);
    assert!(lock(&fixture.carrier.state).accepted_bytes > 16_000_000);
}

#[tokio::test(start_paused = true)]
async fn slow_aggregate_writer_exposes_backlog_or_stall_and_halves_instead_of_claiming_clean_capacity()
 {
    let fixture = SenderFixture::new(WriterMode::Paced(128_000));
    let start = Instant::now();
    let initial = fixture.sender.upload_snapshot(start);
    let mut sampler = UploadSampler::default();
    sampler.prime(fixture.binding(&initial), HubTransportPath::Direct, initial);
    offer_second(&fixture, 0).await;
    offer_second(&fixture, 25).await;
    let snapshot = fixture.sender.upload_snapshot(Instant::now());
    assert!(
        snapshot.counters.stalls > 0
            || snapshot.counters.congested_drops > 0
            || snapshot.queued_bytes > snapshot.bound / 2
    );
    let window = sampler.sample(
        vec![(
            fixture.binding(&snapshot),
            HubTransportPath::Direct,
            snapshot,
        )],
        Instant::now(),
    );
    let mut estimate = UploadEstimate::new(4_000_000, start);
    assert!(estimate.record(window, Instant::now()));
    assert_eq!(estimate.admission_bps(), 2_000_000);
    assert_eq!(estimate.budget().children(2_500_000, 0, true), 0);
}

#[tokio::test(start_paused = true)]
async fn immediate_writer_failure_is_negative_even_without_any_receiver_report() {
    let fixture = SenderFixture::new(WriterMode::Failed);
    let start = Instant::now();
    let initial = fixture.sender.upload_snapshot(start);
    let mut sampler = UploadSampler::default();
    sampler.prime(fixture.binding(&initial), HubTransportPath::Direct, initial);
    offer_second(&fixture, 0).await;
    let snapshot = fixture.sender.upload_snapshot(Instant::now());
    assert!(snapshot.counters.failures > 0);
    assert_eq!(snapshot.counters.completed_bytes, 0);
    let window = sampler.sample(
        vec![(
            fixture.binding(&snapshot),
            HubTransportPath::Direct,
            snapshot,
        )],
        Instant::now(),
    );
    let mut estimate = UploadEstimate::new(4_000_000, start);
    assert!(estimate.record(window, Instant::now()));
    assert_eq!(estimate.admission_bps(), 2_000_000);
}

#[tokio::test(start_paused = true)]
async fn successful_discard_completion_is_not_delivery_and_missing_feedback_never_raises() {
    let fixture = SenderFixture::new(WriterMode::SuccessfulDiscard);
    let start = Instant::now();
    let initial = fixture.sender.upload_snapshot(start);
    let mut sampler = UploadSampler::default();
    sampler.prime(fixture.binding(&initial), HubTransportPath::Direct, initial);
    let mut estimate = UploadEstimate::new(4_000_000, start);
    for second in 0..12 {
        offer_second(&fixture, second * 25).await;
        let snapshot = fixture.sender.upload_snapshot(Instant::now());
        let window = sampler.sample(
            vec![(
                fixture.binding(&snapshot),
                HubTransportPath::Direct,
                snapshot,
            )],
            Instant::now(),
        );
        assert!(window.completed_bytes > 0);
        assert_eq!(window.receivers_clean, None);
        assert!(!estimate.record(window, Instant::now()));
    }
    assert_eq!(estimate.admission_bps(), 4_000_000);
    let current = fixture.sender.upload_snapshot(Instant::now());
    assert!(sampler.feedback(
        fixture.binding(&current),
        receiver_report(0, 0),
        Instant::now()
    ));
    offer_second(&fixture, 300).await;
    let snapshot = fixture.sender.upload_snapshot(Instant::now());
    let window = sampler.sample(
        vec![(
            fixture.binding(&snapshot),
            HubTransportPath::Direct,
            snapshot,
        )],
        Instant::now(),
    );
    assert!(window.completed_bytes > 0);
    assert_eq!(window.receivers_clean, Some(false));
    assert!(!estimate.record(window, Instant::now()));
    assert_eq!(estimate.admission_bps(), 4_000_000);
    for second in 1..=2 {
        let current = fixture.sender.upload_snapshot(Instant::now());
        assert!(sampler.feedback(
            fixture.binding(&current),
            receiver_report(0, 0),
            Instant::now()
        ));
        offer_second(&fixture, (12 + second) * 25).await;
        let snapshot = fixture.sender.upload_snapshot(Instant::now());
        let window = sampler.sample(
            vec![(
                fixture.binding(&snapshot),
                HubTransportPath::Direct,
                snapshot,
            )],
            Instant::now(),
        );
        assert!(window.completed_bytes > 0);
        assert_eq!(window.receivers_clean, Some(false));
        assert_eq!(estimate.record(window, Instant::now()), second == 2);
    }
    assert_eq!(estimate.admission_bps(), 2_000_000);
}

#[tokio::test(start_paused = true)]
async fn blocked_open_times_out_as_stall_but_pause_and_resume_do_not_credit_old_activity() {
    let fixture = SenderFixture::new(WriterMode::Blocked);
    fixture.sender.push(
        LaneKey::own(TrackKind::SCREEN, 0),
        &fixture.frame(0, true),
        256 * 1024,
    );
    settle().await;
    let before = fixture.sender.upload_snapshot(Instant::now());
    assert_eq!(before.pending_video, 1);
    advance(Duration::from_millis(1100)).await;
    settle().await;
    let stalled = fixture.sender.upload_snapshot(Instant::now());
    assert_eq!(stalled.counters.stalls, 1);
    assert_eq!(stalled.counters.completed_bytes, 0);
    fixture
        .sender
        .set_paused(LaneKey::own(TrackKind::SCREEN, 0), true);
    let paused = fixture.sender.upload_snapshot(Instant::now());
    assert!(!Arc::ptr_eq(&before.activity, &paused.activity));
    assert!(paused.paused);
    fixture.sender.push(
        LaneKey::own(TrackKind::SCREEN, 0),
        &fixture.frame(1, false),
        256 * 1024,
    );
    assert_eq!(
        fixture
            .sender
            .upload_snapshot(Instant::now())
            .counters
            .offered_bytes,
        0
    );
    lock(&fixture.carrier.state).mode = WriterMode::SuccessfulDiscard;
    fixture
        .sender
        .set_paused(LaneKey::own(TrackKind::SCREEN, 0), false);
    fixture.sender.push(
        LaneKey::own(TrackKind::SCREEN, 0),
        &fixture.frame(2, true),
        256 * 1024,
    );
    settle().await;
    let resumed = fixture.sender.upload_snapshot(Instant::now());
    assert!(!Arc::ptr_eq(&paused.activity, &resumed.activity));
    assert_eq!(resumed.counters.stalls, 0);
    assert_eq!(resumed.counters.failures, 0);
    assert_eq!(resumed.counters.completed_frames, 1);
}

#[tokio::test(start_paused = true)]
async fn existing_memory_stalled_end_is_broken_pipe_not_a_successful_discard() {
    let sender_peer = RawPeer::new(0);
    let receiver = RawPeer::new(1);
    let (end, _other) = MemoryEnd::pair(
        carrier_peer(sender_peer.peer, &sender_peer.device),
        carrier_peer(receiver.peer, &receiver.device),
    );
    end.set_flow(Flow::Stalled);
    let mut stream = end
        .open_frame_stream(FrameLane::Video)
        .await
        .expect("memory stream");
    use tokio::io::AsyncWriteExt;
    assert_eq!(
        stream
            .write_all(&[1, 2, 3])
            .await
            .expect_err("stalled memory fails")
            .kind(),
        std::io::ErrorKind::BrokenPipe
    );
}

/// A keyframe's stream goes out ahead of the screen's delta frames, so the
/// deltas that need it cannot finish first on a slow round trip; the deltas
/// keep their lane's priority.
#[tokio::test(start_paused = true)]
async fn a_keyframes_stream_is_raised_over_its_lanes_delta_frames() {
    let fixture = SenderFixture::new(WriterMode::SuccessfulDiscard);
    for sequence in 0..3 {
        fixture.sender.push(
            LaneKey::own(TrackKind::SCREEN, 0),
            &fixture.frame(sequence, sequence == 0),
            256 * 1024,
        );
        settle().await;
    }
    assert_eq!(
        lock(&fixture.carrier.state).priorities,
        [
            hub_net::voice_link::VIDEO_STREAM_PRIORITY
                + hub_net::voice_link::KEYFRAME_PRIORITY_RAISE
        ],
        "only the keyframe's stream is raised"
    );
}
