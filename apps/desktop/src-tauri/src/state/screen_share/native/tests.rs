use std::{
    collections::VecDeque,
    sync::{Mutex, atomic::AtomicU64},
    time::Duration,
};

use hub_app::{ShareBestFor, ShareFrameRate, ShareResolution};
use serde_json::json;
use tokio::{sync::oneshot, time::timeout};

use super::super::dto::ResolutionDto;
use super::*;

// -- Fakes --

/// What the fake platform did, in order.
type Log = Arc<Mutex<Vec<String>>>;

fn entries(log: &Log) -> Vec<String> {
    lock(log).clone()
}

/// The fake platform: picks and starts answer from queues, a pick with
/// nothing queued waits until it is cancelled, and every capture logs its
/// start, its rate, its keyframes and its stop.
#[derive(Default)]
struct FakePlatform {
    /// As Windows duplicates a monitor: one capture holds the source, a
    /// second is refused while it does, and only the one holding it resizes.
    exclusive: bool,
    held: Arc<AtomicBool>,
    /// The answers to the next resizes; without one they succeed.
    resizes: Arc<Mutex<VecDeque<Result<(), CaptureFailure>>>>,
    log: Log,
    picks: Mutex<VecDeque<Result<PickOutcome, CaptureFailure>>>,
    starts: Mutex<VecDeque<Result<(), CaptureFailure>>>,
    waiting: Mutex<Option<oneshot::Sender<()>>>,
    sinks: Mutex<Vec<Arc<dyn CaptureSink>>>,
    next: AtomicU64,
}

impl FakePlatform {
    fn queue_pick(&self, answer: Result<PickOutcome, CaptureFailure>) {
        lock(&self.picks).push_back(answer);
    }

    fn queue_start(&self, answer: Result<(), CaptureFailure>) {
        lock(&self.starts).push_back(answer);
    }

    /// The sink of the capture started `index`-th, from 0.
    fn sink(&self, index: usize) -> Arc<dyn CaptureSink> {
        Arc::clone(&lock(&self.sinks)[index])
    }
}

struct FakeCapture {
    exclusive: bool,
    surface: SurfaceDto,
    /// Whether this capture is the one that holds the source.
    holds: AtomicBool,
    held: Arc<AtomicBool>,
    resizes: Arc<Mutex<VecDeque<Result<(), CaptureFailure>>>>,
    number: u64,
    log: Log,
}

impl FakeCapture {
    fn let_go(&self) {
        if self.holds.swap(false, Ordering::AcqRel) {
            self.held.store(false, Ordering::Release);
        }
    }
}

impl RunningCapture for FakeCapture {
    fn make_way(&self, _: &PickedSource) -> Option<MadeWay> {
        if !self.exclusive {
            return None;
        }
        lock(&self.log).push(format!("make way {}", self.number));
        self.let_go();
        Some(Box::pin(async {}))
    }

    fn prepare_resize(&self, next: &PickedSource, config: CaptureConfig) -> Option<ResizeFuture> {
        if !self.exclusive || next.surface != self.surface {
            return None;
        }
        let log = self.log.clone();
        let answer = lock(&self.resizes).pop_front().unwrap_or(Ok(()));
        Some(Box::pin(async move {
            let apply: PreparedResize = Box::new(move |rate| {
                lock(&log).push(format!("resize {} {}", config.height, rate.fps));
                Ok(())
            });
            answer.map(|()| apply)
        }))
    }

    fn set_rate(&self, rate: RateTargets) {
        lock(&self.log).push(format!(
            "rate {} {} {}",
            self.number, rate.bitrate_bps, rate.fps
        ));
    }

    fn request_keyframe(&self) {
        lock(&self.log).push(format!("keyframe {}", self.number));
    }
}

impl Drop for FakeCapture {
    fn drop(&mut self) {
        self.let_go();
        lock(&self.log).push(format!("stop {}", self.number));
    }
}

impl CapturePlatform for FakePlatform {
    fn pick(&self, surface: SurfaceDto) -> BoxFuture<Result<PickOutcome, CaptureFailure>> {
        lock(&self.log).push(format!("pick {surface:?}"));
        if let Some(answer) = lock(&self.picks).pop_front() {
            return Box::pin(async move { answer });
        }
        let (cancel, cancelled) = oneshot::channel();
        *lock(&self.waiting) = Some(cancel);
        Box::pin(async move {
            let _ = cancelled.await;
            Ok(PickOutcome::Cancelled)
        })
    }

    fn cancel_pick(&self) {
        lock(&self.log).push("cancel".to_owned());
        if let Some(cancel) = lock(&self.waiting).take() {
            let _ = cancel.send(());
        }
    }

    fn start(
        &self,
        source: &PickedSource,
        config: CaptureConfig,
        sink: Arc<dyn CaptureSink>,
    ) -> BoxFuture<Result<Box<dyn RunningCapture>, CaptureFailure>> {
        let number = self.next.fetch_add(1, Ordering::AcqRel) + 1;
        let exclusive = self.exclusive;
        let held = Arc::clone(&self.held);
        if exclusive && held.load(Ordering::Acquire) {
            return Box::pin(async { Err(CaptureFailure::Failed) });
        }
        lock(&self.log).push(format!(
            "start {number} {}x{} of {}x{} at {} fps",
            config.width, config.height, source.width, source.height, config.capture_fps,
        ));
        lock(&self.sinks).push(sink);
        let answer = lock(&self.starts).pop_front().unwrap_or(Ok(()));
        let log = Arc::clone(&self.log);
        let resizes = Arc::clone(&self.resizes);
        let surface = source.surface;
        Box::pin(async move {
            answer.map(|()| {
                held.store(exclusive, Ordering::Release);
                Box::new(FakeCapture {
                    number,
                    log,
                    exclusive,
                    surface,
                    holds: AtomicBool::new(exclusive),
                    held,
                    resizes,
                }) as Box<dyn RunningCapture>
            })
        })
    }
}

/// The fake share: it keeps what it is handed and answers frames with
/// `verdict`.
struct FakeLink {
    frames: Mutex<Vec<NativeFrame>>,
    changes: Mutex<Vec<ShareSettings>>,
    ends: Mutex<Vec<CaptureEnd>>,
    verdict: Mutex<FrameVerdict>,
    /// The share refuses every new stream info.
    refuse: AtomicBool,
    /// How often the share heard that its capture is limited.
    limited: AtomicU64,
}

impl Default for FakeLink {
    fn default() -> Self {
        Self {
            frames: Mutex::default(),
            changes: Mutex::default(),
            ends: Mutex::default(),
            verdict: Mutex::new(FrameVerdict::Taken),
            refuse: AtomicBool::new(false),
            limited: AtomicU64::new(0),
        }
    }
}

impl ShareLink for FakeLink {
    fn push_video(&self, frame: NativeFrame) -> FrameVerdict {
        lock(&self.frames).push(frame);
        *lock(&self.verdict)
    }

    fn stream_changed(&self, settings: ShareSettings) -> BoxFuture<Result<(), DesktopStateError>> {
        if self.refuse.load(Ordering::Acquire) {
            return Box::pin(async { Err(not_live()) });
        }
        lock(&self.changes).push(settings);
        Box::pin(async { Ok(()) })
    }

    fn capture_ended(&self, end: CaptureEnd) {
        lock(&self.ends).push(end);
    }

    fn sound_blocked(&self) {}

    fn capture_limited(&self) {
        self.limited.fetch_add(1, Ordering::AcqRel);
    }
}

/// A platform whose next start, once a gate is set, waits for the test.
#[derive(Default)]
struct Gated {
    inner: FakePlatform,
    gate: Mutex<Option<oneshot::Receiver<()>>>,
}

impl Gated {
    /// The next start waits until the returned sender is used or dropped.
    fn hold_next_start(&self) -> oneshot::Sender<()> {
        let (open, gate) = oneshot::channel();
        *lock(&self.gate) = Some(gate);
        open
    }
}

impl CapturePlatform for Gated {
    fn pick(&self, surface: SurfaceDto) -> BoxFuture<Result<PickOutcome, CaptureFailure>> {
        self.inner.pick(surface)
    }
    fn cancel_pick(&self) {
        self.inner.cancel_pick();
    }
    fn start(
        &self,
        source: &PickedSource,
        config: CaptureConfig,
        sink: Arc<dyn CaptureSink>,
    ) -> BoxFuture<Result<Box<dyn RunningCapture>, CaptureFailure>> {
        let started = self.inner.start(source, config, sink);
        let gate = lock(&self.gate).take();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            started.await
        })
    }
}

fn source(width: u32, height: u32) -> PickedSource {
    PickedSource {
        title: String::new(),
        number: None,
        surface: SurfaceDto::Monitor,
        width,
        height,
        monitor: None,
        content: Arc::new(()),
    }
}

fn quality(resolution: ShareResolution, frame_rate: ShareFrameRate) -> ShareQuality {
    ShareQuality {
        resolution,
        frame_rate,
        best_for: ShareBestFor::Motion,
    }
}

fn p1080_30() -> ShareQuality {
    quality(ShareResolution::P1080, ShareFrameRate::Fps30)
}

fn frame(keyframe: bool) -> NativeFrame {
    NativeFrame {
        keyframe,
        timestamp_us: 1_000,
        capture_unix_us: 0,
        payload: vec![0, 0, 0, 1, 0x65],
    }
}

fn kind_of<T: std::fmt::Debug>(result: Result<T, DesktopStateError>) -> ScreenShareErrorKind {
    match result {
        Err(DesktopStateError::ScreenShare(kind)) => kind,
        other => panic!("expected a screen share refusal, got {other:?}"),
    }
}

async fn started(
    platform: &Arc<FakePlatform>,
    link: &Arc<FakeLink>,
    quality: ShareQuality,
    sound: bool,
) -> Arc<NativeShare> {
    NativeShare::start(
        Arc::clone(platform) as Arc<dyn CapturePlatform>,
        Arc::clone(link) as Arc<dyn ShareLink>,
        source(3_024, 1_964),
        quality,
        sound,
    )
    .await
    .unwrap()
}

// -- The capture's lifecycle --

#[tokio::test]
async fn preview_names_only_the_committed_source_and_stops_with_the_share() {
    let platform = Arc::new(FakePlatform::default());
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), false).await;
    let game = PickedSource {
        surface: SurfaceDto::Window,
        title: "Godot".into(),
        ..source(1_200, 800)
    };
    link.refuse.store(true, Ordering::Release);
    assert!(share.change_source(Some(game.clone())).await.is_err());
    assert_eq!(share.preview().unwrap().surface, SurfaceDto::Monitor);
    link.refuse.store(false, Ordering::Release);
    share.change_source(Some(game)).await.unwrap();
    let preview = share.preview().unwrap();
    assert_eq!(preview.title, "Godot");
    assert_eq!(preview.surface, SurfaceDto::Window);
    assert!(preview.nv12.is_none());
    share.close();
    assert!(share.preview().is_err());
}

#[tokio::test]
async fn a_share_captures_the_picked_source_fitted_into_its_quality() {
    let platform = Arc::new(FakePlatform::default());
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), true).await;
    assert_eq!(
        entries(&platform.log),
        ["start 1 1662x1080 of 3024x1964 at 30 fps"]
    );
    let settings = share.settings();
    assert_eq!(settings.quality, p1080_30());
    assert_eq!(settings.stream.codec, AudioCodecProfile::H264_ANNEXB);
    assert_eq!(
        (settings.stream.width, settings.stream.height),
        (1_662, 1_080)
    );
    assert_eq!(settings.stream.fps, 30);
    assert!(settings.stream.audio);
}

#[tokio::test]
async fn a_capture_that_does_not_start_is_refused_and_nothing_runs() {
    let platform = Arc::new(FakePlatform::default());
    platform.queue_start(Err(CaptureFailure::Denied));
    let link: Arc<dyn ShareLink> = Arc::new(FakeLink::default());
    let refused = NativeShare::start(
        Arc::clone(&platform) as Arc<dyn CapturePlatform>,
        link,
        source(1_920, 1_080),
        p1080_30(),
        false,
    )
    .await;
    assert_eq!(
        kind_of(refused.map(drop)),
        ScreenShareErrorKind::CaptureDenied
    );
    assert_eq!(
        entries(&platform.log),
        ["start 1 1920x1080 of 1920x1080 at 30 fps"],
        "nothing ran, so nothing stops"
    );
}

#[tokio::test]
async fn frames_of_the_running_capture_reach_the_share_with_its_answer() {
    let platform = Arc::new(FakePlatform::default());
    let link = Arc::new(FakeLink::default());
    let _share = started(&platform, &link, p1080_30(), true).await;
    let sink = platform.sink(0);
    assert_eq!(sink.video(frame(true)), FrameVerdict::Taken);
    *lock(&link.verdict) = FrameVerdict::KeyframeNext;
    assert_eq!(sink.video(frame(false)), FrameVerdict::KeyframeNext);
    assert_eq!(lock(&link.frames).len(), 2);
}

#[tokio::test]
async fn a_source_chosen_in_the_apps_own_picker_is_shared_without_the_system_picker() {
    let platform = Arc::new(FakePlatform::default());
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), false).await;
    share
        .change_source(Some(PickedSource {
            surface: SurfaceDto::Window,
            ..source(1_200, 800)
        }))
        .await
        .unwrap();
    assert_eq!(
        entries(&platform.log),
        [
            "start 1 1662x1080 of 3024x1964 at 30 fps",
            "start 2 1200x800 of 1200x800 at 30 fps",
            "stop 1",
        ]
    );
}

#[tokio::test]
async fn a_chosen_source_the_picker_never_listed_is_refused() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    let mut input = start_input("window", false);
    input.source = Some("w:1".to_owned());
    assert_eq!(
        kind_of(state.screen_share_start_native(input, sink()).await),
        ScreenShareErrorKind::CaptureFailed
    );
    assert!(entries(&platform.log).is_empty());
}

#[tokio::test]
async fn changing_the_source_starts_the_new_capture_before_the_old_one_stops() {
    let platform = Arc::new(FakePlatform::default());
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), false).await;
    platform.queue_pick(Ok(PickOutcome::Picked(PickedSource {
        surface: SurfaceDto::Window,
        ..source(1_200, 800)
    })));
    share.change_source(None).await.unwrap();
    assert_eq!(
        entries(&platform.log),
        [
            "start 1 1662x1080 of 3024x1964 at 30 fps",
            "pick Monitor",
            "start 2 1200x800 of 1200x800 at 30 fps",
            "stop 1",
        ]
    );
    // The old capture's frames are turned back; the new one's go through.
    assert_eq!(
        platform.sink(0).video(frame(true)),
        FrameVerdict::KeyframeNext
    );
    assert_eq!(platform.sink(1).video(frame(true)), FrameVerdict::Taken);
    assert_eq!(lock(&link.frames).len(), 1);
    // The viewers hear of the new size.
    let changes = lock(&link.changes);
    assert_eq!(changes.len(), 1);
    assert_eq!(
        (changes[0].stream.width, changes[0].stream.height),
        (1_200, 800)
    );
}

#[tokio::test]
async fn a_cancelled_picker_or_a_new_source_that_fails_keeps_the_old_capture() {
    let platform = Arc::new(FakePlatform::default());
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), false).await;

    platform.queue_pick(Ok(PickOutcome::Cancelled));
    assert_eq!(
        kind_of(share.change_source(None).await),
        ScreenShareErrorKind::CaptureCancelled
    );
    platform.queue_pick(Ok(PickOutcome::Picked(source(800, 600))));
    platform.queue_start(Err(CaptureFailure::Failed));
    assert_eq!(
        kind_of(share.change_source(None).await),
        ScreenShareErrorKind::CaptureFailed
    );
    platform.queue_pick(Err(CaptureFailure::Denied));
    assert_eq!(
        kind_of(share.change_source(None).await),
        ScreenShareErrorKind::CaptureDenied
    );

    assert!(
        !entries(&platform.log).iter().any(|entry| entry == "stop 1"),
        "the first capture runs on"
    );
    assert_eq!(platform.sink(0).video(frame(true)), FrameVerdict::Taken);
    assert!(lock(&link.changes).is_empty());
    assert_eq!(share.settings().stream.width, 1_662);
}

#[tokio::test]
async fn a_new_quality_starts_the_capture_over_and_the_sound_alone_only_tells_the_share() {
    let platform = Arc::new(FakePlatform::default());
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), false).await;

    share
        .update(quality(ShareResolution::P720, ShareFrameRate::Fps60), false)
        .await
        .unwrap();
    share
        .update(quality(ShareResolution::P720, ShareFrameRate::Fps60), true)
        .await
        .unwrap();
    assert_eq!(
        entries(&platform.log),
        [
            "start 1 1662x1080 of 3024x1964 at 30 fps",
            "start 2 1108x720 of 3024x1964 at 60 fps",
            "stop 1",
        ]
    );
    let changes = lock(&link.changes);
    assert_eq!(changes.len(), 2);
    assert_eq!(
        changes[0].quality,
        quality(ShareResolution::P720, ShareFrameRate::Fps60)
    );
    assert_eq!(changes[0].stream.fps, 60);
    assert!(!changes[0].stream.audio);
    assert_eq!(changes[1].stream.width, 1_108, "the same capture");
    assert!(changes[1].stream.audio);
    assert!(share.settings().stream.audio);
}

#[tokio::test]
async fn targets_aim_the_running_capture_and_a_smaller_preset_starts_it_over() {
    let platform = Arc::new(FakePlatform::default());
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), false).await;

    share.observe(&SharerEventDto::Targets {
        encoding: 0,
        bitrate_bps: 1_750_000,
        fps: 15,
        resolution: ResolutionDto::P1080,
    });
    share.observe(&SharerEventDto::KeyframeWanted { encoding: 0 });
    assert_eq!(
        entries(&platform.log)[1..],
        ["rate 1 1750000 15", "keyframe 1"]
    );

    share.observe(&SharerEventDto::Targets {
        encoding: 0,
        bitrate_bps: 1_000_000,
        fps: 15,
        resolution: ResolutionDto::P720,
    });
    timeout(Duration::from_secs(5), async {
        while lock(&link.changes).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the capture started over at the smaller preset");
    assert_eq!(
        entries(&platform.log)[3..],
        [
            "rate 1 1000000 15",
            "start 2 1108x720 of 3024x1964 at 30 fps",
            "stop 1",
        ]
    );
    let changes = lock(&link.changes);
    assert_eq!(changes[0].quality, p1080_30(), "the quality stays");
    assert_eq!(
        (changes[0].stream.width, changes[0].stream.height),
        (1_108, 720)
    );
}

/// R07: a new stream the share refuses stops the new capture, and the one
/// running goes on as it was, its frames still taken.
#[tokio::test]
async fn a_refused_stream_change_keeps_the_running_capture() {
    let platform = Arc::new(FakePlatform::default());
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), false).await;
    link.refuse.store(true, Ordering::Release);
    assert_eq!(
        kind_of(
            share
                .update(quality(ShareResolution::P720, ShareFrameRate::Fps60), false)
                .await
        ),
        ScreenShareErrorKind::NotLive
    );
    assert_eq!(
        kind_of(share.update(p1080_30(), true).await),
        ScreenShareErrorKind::NotLive
    );
    assert_eq!(
        entries(&platform.log),
        [
            "start 1 1662x1080 of 3024x1964 at 30 fps",
            "start 2 1108x720 of 3024x1964 at 60 fps",
            "stop 2",
        ]
    );
    assert_eq!(platform.sink(0).video(frame(true)), FrameVerdict::Taken);
    assert_eq!(
        platform.sink(1).video(frame(true)),
        FrameVerdict::KeyframeNext
    );
    let settings = share.settings();
    assert_eq!(settings.quality, p1080_30());
    assert_eq!(settings.stream.width, 1_662);
    assert!(!settings.stream.audio, "the refused sound did not stick");
}

#[tokio::test]
async fn exclusive_source_resizes_and_recovers_without_a_second_duplication() {
    let platform = Arc::new(FakePlatform {
        exclusive: true,
        ..Default::default()
    });
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), false).await;
    let smaller = quality(ShareResolution::P720, ShareFrameRate::Fps30);
    link.refuse.store(true, Ordering::Release);
    assert!(share.update(smaller, false).await.is_err());
    assert_eq!(share.settings().stream.height, 1080);
    assert_eq!(
        entries(&platform.log).len(),
        1,
        "refusal cancelled the staged pipeline"
    );
    link.refuse.store(false, Ordering::Release);
    share.update(smaller, false).await.unwrap();
    share.update(p1080_30(), false).await.unwrap();
    assert_eq!(platform.next.load(Ordering::Acquire), 1);
    assert_eq!(
        entries(&platform.log),
        [
            "start 1 1662x1080 of 3024x1964 at 30 fps",
            "resize 720 30",
            "resize 1080 30"
        ]
    );
    assert_eq!(platform.sink(0).video(frame(true)), FrameVerdict::Taken);
}

#[tokio::test]
async fn live_targets_restore_thirty_fps_on_the_original_exclusive_capture() {
    let platform = Arc::new(FakePlatform {
        exclusive: true,
        ..Default::default()
    });
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), false).await;
    for (resolution, height, fps, bitrate_bps) in [
        (ResolutionDto::P720, 720, 15, 1_800_000),
        (ResolutionDto::P1080, 1080, 30, 2_520_000),
    ] {
        share.observe(&SharerEventDto::Targets {
            encoding: 0,
            bitrate_bps,
            fps,
            resolution,
        });
        timeout(Duration::from_secs(5), async {
            while share.settings().stream.height != height {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the new pipeline committed");
        assert_eq!(
            lock(&share.state).config.rate,
            RateTargets { bitrate_bps, fps }
        );
    }
    assert_eq!(platform.next.load(Ordering::Acquire), 1);
    assert_eq!(
        entries(&platform.log),
        [
            "start 1 1662x1080 of 3024x1964 at 30 fps",
            "rate 1 1800000 15",
            "resize 720 15",
            "rate 1 2520000 30",
            "resize 1080 30",
        ]
    );
}

/// The owner's log of 2026-12-19: the size step was refused, then the frame
/// rate's own step and its way back each tried it again. Whatever becomes of
/// the size, the running capture takes every rate and loses no frame.
#[tokio::test]
async fn a_resize_that_fails_leaves_the_capture_running_at_every_rate_it_is_given() {
    let platform = Arc::new(FakePlatform {
        exclusive: true,
        ..Default::default()
    });
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), false).await;
    for (tries, fps) in [(1, 30), (2, 15), (3, 30)] {
        lock(&platform.resizes).push_back(Err(CaptureFailure::Failed));
        share.observe(&SharerEventDto::Targets {
            encoding: 0,
            bitrate_bps: 2_250_000,
            fps,
            resolution: ResolutionDto::P720,
        });
        timeout(Duration::from_secs(5), async {
            while link.limited.load(Ordering::Acquire) < tries {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the refused size is told");
        assert_eq!(lock(&share.state).config.rate.fps, fps);
        assert_eq!(share.settings().stream.height, 1_080);
        assert_eq!(platform.sink(0).video(frame(false)), FrameVerdict::Taken);
    }
    assert_eq!(
        entries(&platform.log),
        [
            "start 1 1662x1080 of 3024x1964 at 30 fps",
            "rate 1 2250000 30",
            "rate 1 2250000 15",
            "rate 1 2250000 30",
        ],
        "no second capture, and the first one never stopped"
    );
    assert!(lock(&link.changes).is_empty(), "no viewer heard of a size");
}

/// Windows duplicates a monitor once a process. A window shown through its
/// monitor's picture holds that one, so sharing the whole monitor instead
/// was refused for as long as the window ran.
#[tokio::test]
async fn a_shared_window_makes_way_for_its_whole_monitor() {
    let platform = Arc::new(FakePlatform {
        exclusive: true,
        ..Default::default()
    });
    let link = Arc::new(FakeLink::default());
    let window = PickedSource {
        surface: SurfaceDto::Window,
        ..source(1_200, 800)
    };
    let share = NativeShare::start(
        Arc::clone(&platform) as Arc<dyn CapturePlatform>,
        Arc::clone(&link) as Arc<dyn ShareLink>,
        window,
        p1080_30(),
        false,
    )
    .await
    .unwrap();

    // A monitor that does not start leaves the window shared as it was.
    platform.queue_start(Err(CaptureFailure::Failed));
    assert_eq!(
        kind_of(share.change_source(Some(source(1_920, 1_080))).await),
        ScreenShareErrorKind::CaptureFailed
    );
    assert_eq!(platform.sink(0).video(frame(true)), FrameVerdict::Taken);
    assert_eq!(share.settings().stream.width, 1_200);

    share
        .change_source(Some(source(1_920, 1_080)))
        .await
        .expect("the window gave the monitor up");
    assert_eq!(share.settings().stream.width, 1_920);
    assert_eq!(platform.sink(2).video(frame(true)), FrameVerdict::Taken);
    assert_eq!(
        entries(&platform.log),
        [
            "start 1 1200x800 of 1200x800 at 30 fps",
            "make way 1",
            "start 2 1920x1080 of 1920x1080 at 30 fps",
            "make way 1",
            "start 3 1920x1080 of 1920x1080 at 30 fps",
            "stop 1",
        ]
    );
}

/// R07: targets for a smaller preset that come while the capture starts
/// over at it start it over once.
#[tokio::test]
async fn targets_that_repeat_a_pending_resize_start_the_capture_over_once() {
    let platform = Arc::new(FakePlatform::default());
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), false).await;
    let smaller = SharerEventDto::Targets {
        encoding: 0,
        bitrate_bps: 1_000_000,
        fps: 30,
        resolution: ResolutionDto::P720,
    };
    share.observe(&smaller);
    share.observe(&smaller);
    share.observe(&smaller);
    timeout(Duration::from_secs(5), async {
        while lock(&link.changes).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the capture started over");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let starts: Vec<String> = entries(&platform.log)
        .into_iter()
        .filter(|entry| entry.starts_with("start"))
        .collect();
    assert_eq!(
        starts,
        [
            "start 1 1662x1080 of 3024x1964 at 30 fps",
            "start 2 1108x720 of 3024x1964 at 30 fps",
        ]
    );
    assert_eq!(lock(&link.changes).len(), 1);
}

#[tokio::test]
async fn closing_stops_the_capture_and_turns_back_whatever_it_still_hands_on() {
    let platform = Arc::new(FakePlatform::default());
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), true).await;
    assert!(share.close());
    assert!(!share.close(), "once");
    assert_eq!(entries(&platform.log)[1..], ["stop 1"]);
    let sink = platform.sink(0);
    assert_eq!(sink.video(frame(true)), FrameVerdict::KeyframeNext);
    sink.ended(CaptureEnd::Failed);
    assert!(lock(&link.frames).is_empty());
    assert!(lock(&link.ends).is_empty(), "a closed share tells nothing");
    assert_eq!(
        kind_of(share.update(p1080_30(), false).await),
        ScreenShareErrorKind::NotLive
    );
}

#[tokio::test]
async fn a_capture_that_stops_on_its_own_closes_the_share_and_says_why_once() {
    let platform = Arc::new(FakePlatform::default());
    let link = Arc::new(FakeLink::default());
    let share = started(&platform, &link, p1080_30(), false).await;
    let sink = platform.sink(0);
    sink.ended(CaptureEnd::SourceClosed);
    sink.ended(CaptureEnd::Failed);
    assert_eq!(*lock(&link.ends), [CaptureEnd::SourceClosed]);
    assert_eq!(entries(&platform.log)[1..], ["stop 1"]);
    assert!(share.is_closed());
}

#[tokio::test]
async fn a_capture_that_starts_after_its_share_closed_is_stopped_at_once() {
    let platform = Arc::new(Gated::default());
    let link: Arc<dyn ShareLink> = Arc::new(FakeLink::default());
    let share = NativeShare::start(
        Arc::clone(&platform) as Arc<dyn CapturePlatform>,
        link,
        source(1_920, 1_080),
        p1080_30(),
        false,
    )
    .await
    .unwrap();
    let open = platform.hold_next_start();
    let updating = tokio::spawn({
        let share = Arc::clone(&share);
        async move {
            share
                .update(quality(ShareResolution::P720, ShareFrameRate::Fps30), false)
                .await
        }
    });
    timeout(Duration::from_secs(5), async {
        while entries(&platform.inner.log).len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    share.close();
    open.send(()).unwrap();
    assert_eq!(
        kind_of(updating.await.unwrap()),
        ScreenShareErrorKind::NotLive
    );
    assert_eq!(
        entries(&platform.inner.log),
        [
            "start 1 1920x1080 of 1920x1080 at 30 fps",
            "start 2 1280x720 of 1920x1080 at 30 fps",
            "stop 1",
            "stop 2",
        ]
    );
}

// -- The desktop's native commands --

fn open_state() -> (tempfile::TempDir, DesktopState) {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    (directory, state)
}

/// Gives `state` the fake platform as its native capture.
fn with_platform(state: &DesktopState) -> Arc<FakePlatform> {
    let platform = Arc::new(FakePlatform::default());
    let installed = state.screen_share.native.set(NativeCapturer::new(
        Arc::clone(&platform) as Arc<dyn CapturePlatform>
    ));
    assert!(installed.is_ok());
    platform
}

fn start_input(surface: &str, sound: bool) -> NativeShareInput {
    serde_json::from_value(json!({
        "surface": surface,
        "quality": { "resolution": "p1080", "frameRate": 30, "bestFor": "motion" },
        "sound": sound,
    }))
    .unwrap()
}

fn update_input() -> NativeUpdateInput {
    serde_json::from_value(json!({
        "quality": { "resolution": "p720", "frameRate": 15, "bestFor": "text" },
        "sound": false,
    }))
    .unwrap()
}

fn sink() -> SharerSink {
    Arc::new(|_| true)
}

#[tokio::test]
async fn without_a_native_capture_the_native_commands_are_refused() {
    let (_directory, state) = open_state();
    assert_eq!(
        kind_of(
            state
                .screen_share_start_native(start_input("monitor", false), sink())
                .await
        ),
        ScreenShareErrorKind::CaptureUnavailable
    );
    assert_eq!(
        kind_of(
            state
                .screen_share_change_source_native(NativeChangeInput::default())
                .await
        ),
        ScreenShareErrorKind::NotLive
    );
    assert_eq!(
        kind_of(state.screen_share_update_native(update_input()).await),
        ScreenShareErrorKind::NotLive
    );
}

#[tokio::test]
async fn the_settings_offer_sound_only_where_the_platform_captures_it() {
    let (_directory, state) = open_state();
    with_platform(&state);
    let value = serde_json::to_value(state.screen_share_settings()).unwrap();
    assert_eq!(value["capture"], json!("native"));
    // These tests' sound probe answers no.
    assert_eq!(value["streamAudio"], json!(false));
}

#[tokio::test]
async fn a_cancelled_or_denied_pick_starts_nothing_and_holds_nothing() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    platform.queue_pick(Ok(PickOutcome::Cancelled));
    assert_eq!(
        kind_of(
            state
                .screen_share_start_native(start_input("window", true), sink())
                .await
        ),
        ScreenShareErrorKind::CaptureCancelled
    );
    platform.queue_pick(Err(CaptureFailure::Denied));
    assert_eq!(
        kind_of(
            state
                .screen_share_start_native(start_input("monitor", true), sink())
                .await
        ),
        ScreenShareErrorKind::CaptureDenied
    );
    assert_eq!(entries(&platform.log), ["pick Window", "pick Monitor"]);
    assert!(lock(&state.screen_share.publish).is_empty());
}

#[tokio::test]
async fn a_capture_refused_by_the_system_is_denied_and_holds_nothing() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    platform.queue_pick(Ok(PickOutcome::Picked(source(1_920, 1_080))));
    platform.queue_start(Err(CaptureFailure::Denied));
    assert_eq!(
        kind_of(
            state
                .screen_share_start_native(start_input("monitor", false), sink())
                .await
        ),
        ScreenShareErrorKind::CaptureDenied
    );
    assert!(lock(&state.screen_share.publish).is_empty());
}

#[tokio::test]
async fn without_a_call_the_capture_that_started_stops_again() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    platform.queue_pick(Ok(PickOutcome::Picked(source(1_920, 1_080))));
    assert_eq!(
        kind_of(
            state
                .screen_share_start_native(start_input("monitor", false), sink())
                .await
        ),
        ScreenShareErrorKind::NotInCall
    );
    assert_eq!(
        entries(&platform.log),
        [
            "pick Monitor",
            "start 1 1920x1080 of 1920x1080 at 30 fps",
            "stop 1",
        ]
    );
    assert!(lock(&state.screen_share.publish).is_empty());
}

#[tokio::test]
async fn sound_that_cannot_be_captured_stops_the_capture_that_started() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    platform.queue_pick(Ok(PickOutcome::Picked(source(1_920, 1_080))));
    assert_eq!(
        kind_of(
            state
                .screen_share_start_native(start_input("monitor", true), sink())
                .await
        ),
        ScreenShareErrorKind::SoundUnavailable
    );
    assert_eq!(
        entries(&platform.log),
        [
            "pick Monitor",
            "start 1 1920x1080 of 1920x1080 at 30 fps",
            "stop 1",
        ]
    );
    assert!(lock(&state.screen_share.publish).is_empty());
}

/// R03: the webview's Stop while the picker is open closes the picker, and
/// the start that waited on it is cancelled with nothing started.
#[tokio::test]
async fn the_webviews_stop_closes_an_open_picker_and_cancels_the_start() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    let stopping = async {
        timeout(Duration::from_secs(5), async {
            while entries(&platform.log).is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the picker is open");
        state.screen_share_cancel_pick_native();
    };
    let (started, ()) = tokio::join!(
        state.screen_share_start_native(start_input("window", false), sink()),
        stopping
    );
    assert_eq!(kind_of(started), ScreenShareErrorKind::CaptureCancelled);
    assert_eq!(entries(&platform.log), ["pick Window", "cancel"]);
    assert!(lock(&state.screen_share.publish).is_empty());
}

/// R03: a picker that never answers is closed after `PICK_TIMEOUT`, so it
/// cannot hold every later start.
#[tokio::test(start_paused = true)]
async fn a_picker_that_never_answers_is_closed_as_cancelled() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    let started = state
        .screen_share_start_native(start_input("monitor", false), sink())
        .await;
    assert_eq!(kind_of(started), ScreenShareErrorKind::CaptureCancelled);
    assert_eq!(entries(&platform.log), ["pick Monitor", "cancel"]);
}

#[tokio::test]
async fn while_live_another_start_is_refused_before_any_picker() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    lock(&state.screen_share.publish).insert(hub_app::TrackKind::SCREEN, PublishSlot::new(7));
    assert_eq!(
        kind_of(
            state
                .screen_share_start_native(start_input("monitor", false), sink())
                .await
        ),
        ScreenShareErrorKind::AlreadyLive
    );
    assert!(entries(&platform.log).is_empty(), "no picker opened");
}

/// R02: the app locks while the capture starts: the capture stops before
/// the share would go live, and nothing is held.
#[tokio::test]
async fn a_lock_while_the_capture_starts_stops_it_before_going_live() {
    let (_directory, state) = open_state();
    state
        .create_account_with_password(Some("native lock password".to_owned()))
        .await
        .unwrap();
    let platform = Arc::new(Gated::default());
    let installed = state.screen_share.native.set(NativeCapturer::new(
        Arc::clone(&platform) as Arc<dyn CapturePlatform>
    ));
    assert!(installed.is_ok());
    platform
        .inner
        .queue_pick(Ok(PickOutcome::Picked(source(1_920, 1_080))));
    let open = platform.hold_next_start();
    let locking = async {
        timeout(Duration::from_secs(5), async {
            while entries(&platform.inner.log).len() < 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the capture is starting");
        state.app_lock().unwrap();
        open.send(()).unwrap();
    };
    let (started, ()) = tokio::join!(
        state.screen_share_start_native(start_input("monitor", false), sink()),
        locking
    );
    assert!(matches!(
        started,
        Err(DesktopStateError::AppLock(AppLockErrorKind::Locked))
    ));
    assert_eq!(
        entries(&platform.inner.log),
        [
            "pick Monitor",
            "start 1 1920x1080 of 1920x1080 at 30 fps",
            "stop 1",
        ]
    );
    assert!(lock(&state.screen_share.publish).is_empty());
}

/// A live native share in `state`'s slot, numbered `generation`, fed by the
/// fake platform; the share's link is the desktop's own.
async fn hold_native_share(
    state: &DesktopState,
    platform: &Arc<FakePlatform>,
    generation: u64,
) -> Arc<NativeShare> {
    let link = Arc::new(DesktopLink {
        id: 9,
        screen: Arc::downgrade(&state.screen_share),
        app: Arc::clone(&state.app),
        sequence: AtomicU64::new(0),
        sink: sink(),
        runtime: tokio::runtime::Handle::current(),
    });
    let share = NativeShare::start(
        Arc::clone(platform) as Arc<dyn CapturePlatform>,
        link,
        source(1_920, 1_080),
        p1080_30(),
        true,
    )
    .await
    .unwrap();
    let mut slot = PublishSlot::new(generation);
    slot.native = Some(NativeSlot {
        id: 9,
        share: Arc::clone(&share),
    });
    lock(&state.screen_share.publish).insert(hub_app::TrackKind::SCREEN, slot);
    share
}

#[tokio::test]
async fn the_live_native_share_changes_source_and_quality_through_its_commands() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    let _share = hold_native_share(&state, &platform, 7).await;

    platform.queue_pick(Ok(PickOutcome::Cancelled));
    assert_eq!(
        kind_of(
            state
                .screen_share_change_source_native(NativeChangeInput::default())
                .await
        ),
        ScreenShareErrorKind::CaptureCancelled
    );
    platform.queue_pick(Ok(PickOutcome::Picked(source(1_280, 720))));
    // Hub-app has no call, so it refuses the new stream info: the refusal is
    // told, the new capture stops, and the one running goes on (R07).
    assert_eq!(
        kind_of(
            state
                .screen_share_change_source_native(NativeChangeInput::default())
                .await
        ),
        ScreenShareErrorKind::NotInCall
    );
    assert_eq!(
        kind_of(state.screen_share_update_native(update_input()).await),
        ScreenShareErrorKind::NotInCall
    );
    assert_eq!(
        entries(&platform.log),
        [
            "start 1 1920x1080 of 1920x1080 at 30 fps",
            "pick Monitor",
            "pick Monitor",
            "start 2 1280x720 of 1280x720 at 30 fps",
            "stop 2",
            "start 3 1280x720 of 1920x1080 at 15 fps",
            "stop 3",
        ]
    );
}

/// R04: a share's sound that looks blocked reaches the webview as
/// `sound_blocked`, and only while the native share's slot is the live one.
#[tokio::test]
async fn a_blocked_sound_is_told_to_the_webview_while_the_share_is_live() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    let events = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&events);
    let link = DesktopLink {
        id: 9,
        screen: Arc::downgrade(&state.screen_share),
        app: Arc::clone(&state.app),
        sequence: AtomicU64::new(0),
        sink: Arc::new(move |event| {
            lock(&kept).push(serde_json::to_value(event).unwrap());
            true
        }),
        runtime: tokio::runtime::Handle::current(),
    };
    link.sound_blocked();
    assert!(lock(&events).is_empty(), "no live share");
    let _share = hold_native_share(&state, &platform, 7).await;
    link.sound_blocked();
    assert_eq!(*lock(&events), [json!({ "type": "sound_blocked" })]);
}

#[tokio::test]
async fn native_frames_go_through_the_slots_push_gate() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    let _share = hold_native_share(&state, &platform, 7).await;
    let sink = platform.sink(0);
    // The gate takes nothing before a keyframe; hub-app, in no call, refuses
    // the keyframe, and the gate waits for the next one.
    assert_eq!(sink.video(frame(false)), FrameVerdict::KeyframeNext);
    assert_eq!(sink.video(frame(true)), FrameVerdict::KeyframeNext);
    // A frame of another native share in the slot is turned back.
    lock(&state.screen_share.publish)
        .get_mut(&hub_app::TrackKind::SCREEN)
        .unwrap()
        .native
        .as_mut()
        .unwrap()
        .id = 10;
    assert_eq!(sink.video(frame(true)), FrameVerdict::KeyframeNext);
}

#[tokio::test]
async fn emptying_the_slot_stops_the_native_capture() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    let share = hold_native_share(&state, &platform, 7).await;
    assert!(
        state
            .screen_share
            .finish_publication(hub_app::TrackKind::SCREEN, 7)
    );
    assert!(share.is_closed());
    assert_eq!(entries(&platform.log)[1..], ["stop 1"]);
}

#[tokio::test]
async fn the_lock_stops_the_native_capture_at_once_and_closes_an_open_picker() {
    let (_directory, state) = open_state();
    let platform = with_platform(&state);
    let share = hold_native_share(&state, &platform, 7).await;
    state.screen_share_lock_stop().await;
    assert!(share.is_closed());
    assert_eq!(entries(&platform.log)[1..], ["cancel", "stop 1"]);
    assert!(
        lock(&state.screen_share.publish)
            .get(&hub_app::TrackKind::SCREEN)
            .is_none_or(|slot| slot.native.is_none()),
        "no capture is held"
    );
}

#[tokio::test]
async fn a_lock_while_the_picker_is_open_refuses_the_start() {
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(DesktopState::open(Some(directory.path())).unwrap());
    state
        .create_account_with_password(Some("native lock password".to_owned()))
        .await
        .unwrap();
    let platform = with_platform(&state);
    let starting = tokio::spawn({
        let state = Arc::clone(&state);
        async move {
            state
                .screen_share_start_native(start_input("monitor", false), sink())
                .await
        }
    });
    timeout(Duration::from_secs(5), async {
        while lock(&platform.waiting).is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the picker opened");
    // As the lock command does: lock, then stop sharing.
    state.app_lock().unwrap();
    state.screen_share_lock_stop().await;
    match starting.await.unwrap() {
        Err(DesktopStateError::AppLock(AppLockErrorKind::Locked)) => {}
        other => panic!("expected the app lock to refuse, got {other:?}"),
    }
    assert_eq!(entries(&platform.log), ["pick Monitor", "cancel"]);
    assert!(lock(&state.screen_share.publish).is_empty());

    // A locked app opens no picker at all.
    assert!(matches!(
        state
            .screen_share_start_native(start_input("monitor", false), sink())
            .await,
        Err(DesktopStateError::AppLock(AppLockErrorKind::Locked))
    ));
    assert_eq!(entries(&platform.log).len(), 2);
}

#[test]
fn a_share_queue_near_full_is_under_pressure() {
    assert!(!super::pressured(None));
    assert!(!super::pressured(Some(8)));
    assert!(!super::pressured(Some(super::PUSH_ROOM_LOW + 1)));
    assert!(super::pressured(Some(super::PUSH_ROOM_LOW)));
    assert!(super::pressured(Some(0)));
}
