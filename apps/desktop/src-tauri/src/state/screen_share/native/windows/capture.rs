//! One native capture on Windows: a thread of its own that steps at the
//! share's frame rate ([`Pump`]), takes the newest picture of its source,
//! crops, scales and converts it on the GPU, and hands it to the encoder;
//! what the encoder makes goes to the capture's sink.
//!
//! - A monitor is captured with Desktop Duplication, the pointer drawn in.
//! - A window is captured the way [`WaySelector`] picks each step: its
//!   monitor cropped to its client area while nothing covers it, else its own
//!   Windows Graphics Capture. A window capture that draws a yellow border
//!   (always on Windows 10) is closed while the crop is used; one without a
//!   border stands by, so a switch back is instant. A switch to a window
//!   capture that has no picture yet shows the crop's last one until it has.
//!   A minimized window keeps its last picture.
//! - Windows gives a process one duplication of a monitor, and refuses a
//!   second with `E_INVALIDARG`. So a new size or rate changes the running
//!   capture ([`Setup::resize`]), and a window shown through its monitor's
//!   crop gives the duplication up before that monitor itself is captured
//!   ([`RunningCapture::make_way`]).
//! - A duplication whose access is lost (a mode change, the secure desktop)
//!   is made again at the next step; one that cannot be made for
//!   [`LOST_FOR`] ends a monitor's capture as failed, and sends a window's to
//!   its own capture.
//! - The thread steps on a fixed schedule; a step that runs late moves the
//!   schedule on instead of catching up, so the output never bursts.
//! - Dropping the capture stops its thread without waiting for it.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use hub_core::sync::LockExt;
use windows::Win32::{
    Foundation::HWND,
    Graphics::Direct3D11::ID3D11Texture2D,
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
};

use super::super::{
    CaptureConfig, CaptureEnd, CaptureFailure, CaptureSink, FrameVerdict, MadeWay, NativeFrame,
    NativeStats, NativeWay, PickedSource, PreparedResize, RateTargets, ResizeFuture,
    RunningCapture,
    report::{KeyframeCause, PipelineCounters, PipelineShape, Stage, WayUsed},
};
use super::encoder::Input;
use super::gpu::{
    self, Converter, Duplicator, Gpu, Nv12, READBACK_SLOTS, ReadbackRing, WindowSource,
};
use super::pump::{Pump, Step};
use super::select::{Monitor, Rect, Rotation, Way, WaySelector, holds_crop};

/// How often the capture's numbers go to the share's Stats.
const STATS_EVERY: Duration = Duration::from_secs(10);

/// How a capture of `target` took most of `steps` steps, `cropped` of them
/// through the monitor crop.
pub(crate) fn way_of(target: Target, cropped: u64, steps: u64) -> NativeWay {
    match target {
        Target::Monitor(_) => NativeWay::Monitor,
        Target::Window(_) if cropped * 2 > steps => NativeWay::Crop,
        Target::Window(_) => NativeWay::Window,
    }
}

/// How long a lost duplication may stay unmade.
const LOST_FOR: Duration = Duration::from_secs(2);
/// How often the monitors' layout is read again.
const MONITORS_EVERY: Duration = Duration::from_secs(2);

/// This thread in COM's multithreaded apartment while held.
struct Mta(bool);

impl Mta {
    fn join() -> Self {
        // SAFETY: plain COM initialization of the calling thread, balanced in drop.
        let joined = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self(joined.is_ok())
    }
}

impl Drop for Mta {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
    }
}

/// What a capture shares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Monitor(Monitor),
    /// A window, by its handle.
    Window(isize),
}

/// The encoder a capture feeds (`encoder.rs`; a counter in the measurement).
/// It lives on the capture's thread, where its factory makes it.
pub(crate) trait Encode {
    /// Encodes `input`, captured at `timestamp_us`, as a keyframe if asked.
    fn encode(
        &mut self,
        input: Input<'_>,
        timestamp_us: u64,
        keyframe: bool,
    ) -> windows::core::Result<Vec<NativeFrame>>;
    /// Aims at `rate` from the next picture on.
    fn set_rate(&mut self, rate: RateTargets);
    /// Whether the GPU's encoder runs (else the software one).
    fn hardware(&self) -> bool {
        false
    }
    /// Whether it takes textures on the capture's device (else pictures in
    /// memory, read back).
    fn takes_textures(&self) -> bool {
        false
    }
}

/// Makes a capture's encoder on its thread, for its device and size.
pub(crate) type EncoderFactory =
    Box<dyn Fn(&Gpu, CaptureConfig) -> windows::core::Result<Box<dyn Encode>> + Send>;

/// What a capture counted since it was last read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    /// New pictures the source delivered.
    pub(crate) captured: u64,
    /// Pictures encoded, repeats included.
    pub(crate) encoded: u64,
    /// Of those, the last picture again.
    pub(crate) repeated: u64,
    /// Frames the share took.
    pub(crate) sent: u64,
    /// Steps that used the monitor crop (a window's capture only).
    pub(crate) cropped: u64,
}

/// What the capture's thread and its handle share.
#[derive(Default)]
pub(crate) struct Control {
    stopped: AtomicBool,
    preview_wanted: AtomicBool,
    preview: Mutex<Option<(Instant, Vec<u8>)>>,
    #[cfg(test)]
    steps: AtomicU64,
    keyframe: AtomicBool,
    rate: Mutex<Option<RateTargets>>,
    captured: AtomicU64,
    encoded: AtomicU64,
    repeated: AtomicU64,
    sent: AtomicU64,
    cropped: AtomicU64,
}

impl Control {
    fn take_preview(&self, now: Instant) -> Option<Vec<u8>> {
        self.preview_wanted.store(true, Ordering::Release);
        self.preview
            .lock_unpoisoned()
            .take()
            .filter(|(at, _)| now.saturating_duration_since(*at) <= Duration::from_secs(2))
            .map(|(_, bytes)| bytes)
    }

    /// Includes idle ticks, when a static monitor needs no new coded frame.
    #[cfg(test)]
    pub(super) fn steps(&self) -> u64 {
        self.steps.load(Ordering::Relaxed)
    }

    /// The counts since the last call, which start again from 0 (the
    /// measurement's; the share's Stats come through the sink).
    #[cfg(test)]
    pub(crate) fn take_counts(&self) -> Counts {
        Counts {
            captured: self.captured.swap(0, Ordering::AcqRel),
            encoded: self.encoded.swap(0, Ordering::AcqRel),
            repeated: self.repeated.swap(0, Ordering::AcqRel),
            sent: self.sent.swap(0, Ordering::AcqRel),
            cropped: self.cropped.swap(0, Ordering::AcqRel),
        }
    }
}

/// A running native capture; dropping it stops its thread.
pub(crate) struct WinCapture {
    control: Arc<Control>,
    target: Target,
    changes: mpsc::SyncSender<Change>,
}

/// What the capture's thread is asked to change between two steps.
enum Change {
    Resize(ResizeRequest),
    /// Give up the monitor's duplication a window is cropped from, then say
    /// so.
    MakeWay(tokio::sync::oneshot::Sender<()>),
}

struct ResizeRequest {
    config: CaptureConfig,
    ready: tokio::sync::oneshot::Sender<Result<PreparedResize, CaptureFailure>>,
}

impl WinCapture {
    #[cfg(test)]
    pub(crate) fn control(&self) -> Arc<Control> {
        Arc::clone(&self.control)
    }
}

impl RunningCapture for WinCapture {
    fn take_preview(&self) -> Option<Vec<u8>> {
        self.control.take_preview(Instant::now())
    }

    fn prepare_resize(&self, source: &PickedSource, config: CaptureConfig) -> Option<ResizeFuture> {
        let next = super::target_of(source)?;
        let same = match (self.target, next) {
            (Target::Monitor(a), Target::Monitor(b)) => {
                (a.adapter, a.output) == (b.adapter, b.output)
            }
            _ => self.target == next,
        };
        if !same {
            return None;
        }
        let (ready, reply) = tokio::sync::oneshot::channel();
        let control = Arc::clone(&self.control);
        let sent = self
            .changes
            .try_send(Change::Resize(ResizeRequest { config, ready }))
            .is_ok();
        Some(Box::pin(async move {
            if !sent {
                return Err(CaptureFailure::Failed);
            }
            let apply = reply.await.map_err(|_| CaptureFailure::Failed)??;
            let commit: PreparedResize = Box::new(move |rate| {
                // The caller holds the settings lock and supplies its newest
                // rate. An older queued 15 fps must not undo a 30 fps recovery.
                *control.rate.lock_unpoisoned() = None;
                apply(rate)
            });
            Ok(commit)
        }))
    }

    fn make_way(&self, next: &PickedSource) -> Option<MadeWay> {
        let (Target::Window(_), Some(Target::Monitor(_))) = (self.target, super::target_of(next))
        else {
            return None;
        };
        let (done, gave_up) = tokio::sync::oneshot::channel();
        self.changes.try_send(Change::MakeWay(done)).ok()?;
        Some(Box::pin(async move {
            // A capture that ended meanwhile holds nothing any more.
            let _ = gave_up.await;
        }))
    }

    fn set_rate(&self, rate: RateTargets) {
        *self.control.rate.lock_unpoisoned() = Some(rate);
    }

    fn request_keyframe(&self) {
        self.control.keyframe.store(true, Ordering::Release);
    }
}

impl Drop for WinCapture {
    fn drop(&mut self) {
        self.control.stopped.store(true, Ordering::Release);
    }
}

/// Starts capturing `target` at `config` on a thread of its own, with the
/// encoder `encoder` makes there; returns once the capture runs, or why it
/// could not start. Blocks while the device and the encoder are made.
pub(crate) fn start(
    target: Target,
    config: CaptureConfig,
    sink: Arc<dyn CaptureSink>,
    encoder: EncoderFactory,
) -> Result<WinCapture, CaptureFailure> {
    let control = Arc::new(Control::default());
    let (ready, started) = mpsc::channel();
    let (changes, requests) = mpsc::sync_channel(1);
    let shared = Arc::clone(&control);
    thread::Builder::new()
        .name("share-capture".into())
        .spawn(move || {
            // Windows Graphics Capture and Media Foundation on this thread: COM's
            // multithreaded apartment, joined here rather than assumed.
            let _com = Mta::join();
            let setup = Setup::new(target, config, encoder, requests);
            match setup {
                Ok(setup) => {
                    let _ = ready.send(Ok(()));
                    let end = setup.run(&shared, sink.as_ref());
                    if let Some(end) = end {
                        sink.ended(end);
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, monitor = matches!(target, Target::Monitor(_)), width = config.width, height = config.height, fps = config.rate.fps, "screen share: the native capture did not start");
                    let _ = ready.send(Err(CaptureFailure::Failed));
                }
            }
        })
        .map_err(|_| CaptureFailure::Failed)?;
    started
        .recv()
        .unwrap_or(Err(CaptureFailure::Failed))
        .map(|()| WinCapture {
            control,
            target,
            changes,
        })
}

/// The adapter a capture of `target` runs on: its monitor's, for a window
/// the one its client area is on.
fn adapter_of(target: Target) -> u32 {
    match target {
        Target::Monitor(monitor) => monitor.adapter,
        Target::Window(window) => super::sources::geometry(window)
            .and_then(|geometry| {
                super::sources::monitors()
                    .into_iter()
                    .find(|each| each.monitor.desktop.overlaps(geometry.client))
            })
            .map_or(0, |each| each.monitor.adapter),
    }
}

// One staging slot for the local tile. Never read a full game texture
// back to the CPU or wait for a busy GPU. Failure affects only the tile.
#[derive(Default)]
struct Preview {
    converter: Option<Converter>,
    last: Option<Instant>,
    pending: bool,
    disabled: bool,
}

impl Preview {
    fn submit(
        &mut self,
        gpu: &Gpu,
        control: &Control,
        texture: &ID3D11Texture2D,
        rect: Rect,
        rotation: Rotation,
    ) {
        if self.disabled
            || self.pending
            || !control.preview_wanted.load(Ordering::Acquire)
            || self
                .last
                .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        control.preview_wanted.store(false, Ordering::Release);
        self.last = Some(Instant::now());
        let result = (|| -> windows::core::Result<bool> {
            if self.converter.is_none() {
                self.converter = Some(Converter::new(gpu, 256, 144)?);
            }
            let Some(converter) = self.converter.as_mut() else {
                return Ok(false);
            };
            if !converter.convert(gpu, texture, rect, rotation)? {
                return Ok(false);
            }
            converter.submit(gpu, 0);
            Ok(true)
        })();
        match result {
            Ok(submitted) => self.pending = submitted,
            Err(error) => self.disable(&error),
        }
    }

    fn read(&mut self, gpu: &Gpu, control: &Control) {
        if !self.pending {
            return;
        }
        let (Some(converter), Some(at)) = (&self.converter, self.last) else {
            return;
        };
        let mut picture = Nv12::default();
        match converter.read(gpu, 0, false, &mut picture) {
            Ok(false) => {}
            Ok(true) => {
                self.pending = false;
                if let Ok(mut slot) = control.preview.try_lock() {
                    *slot = Some((at, picture.data));
                }
            }
            Err(error) => self.disable(&error),
        }
    }

    fn disable(&mut self, error: &windows::core::Error) {
        tracing::warn!(%error, "screen share: local preview unavailable");
        self.disabled = true;
        self.pending = false;
        self.converter = None;
    }
}

/// Everything a capture's thread holds.
struct Setup {
    target: Target,
    config: CaptureConfig,
    gpu: Gpu,
    converter: Converter,
    preview: Preview,
    encoder: Box<dyn Encode>,
    factory: EncoderFactory,
    requests: mpsc::Receiver<Change>,
    sources: Sources,
}

impl Setup {
    fn new(
        target: Target,
        config: CaptureConfig,
        factory: EncoderFactory,
        requests: mpsc::Receiver<Change>,
    ) -> windows::core::Result<Self> {
        let gpu = Gpu::on_adapter(adapter_of(target)).inspect_err(
            |error| tracing::warn!(%error, "screen share: D3D adapter setup failed"),
        )?;
        let (converter, encoder) = Self::pipeline(&gpu, config, &factory)?;
        let mut sources = Sources::new(&gpu, target);
        // A monitor that cannot be duplicated, or a window that can be
        // captured neither way, does not start.
        sources.prepare(&gpu)?;
        Ok(Self {
            target,
            config,
            gpu,
            converter,
            preview: Preview::default(),
            encoder,
            factory,
            requests,
            sources,
        })
    }

    fn pipeline(
        gpu: &Gpu,
        config: CaptureConfig,
        factory: &EncoderFactory,
    ) -> windows::core::Result<(Converter, Box<dyn Encode>)> {
        let converter = Converter::new(gpu, u32::from(config.width), u32::from(config.height))
            .inspect_err(
                |error| tracing::warn!(%error, "screen share: video converter setup failed"),
            )?;
        let encoder = factory(gpu, config)
            .inspect_err(|error| tracing::warn!(%error, "screen share: encoder setup failed"))?;
        Ok((converter, encoder))
    }

    // DXGI permits one duplication per output per process. Keep the GPU,
    // source, last picture and timestamp epoch. Stage only the size-dependent
    // objects, and switch at a frame boundary after the new Info is accepted.
    fn resize(&mut self, request: ResizeRequest, control: &Control, report: &mut Report) -> bool {
        let ResizeRequest { mut config, ready } = request;
        if ready.is_closed() {
            return false;
        }
        let Ok((converter, mut encoder)) = Self::pipeline(&self.gpu, config, &self.factory) else {
            let _ = ready.send(Err(CaptureFailure::Failed));
            return false;
        };
        let (commit, decision) = mpsc::channel();
        if ready
            .send(Ok(Box::new(move |rate| {
                commit.send(rate).map_err(|_| CaptureFailure::Failed)
            })))
            .is_err()
        {
            return false;
        }
        // Only this dedicated video worker waits. Cancellation drops the
        // sender. A lock or stop must also interrupt a pending negotiation.
        let rate = loop {
            if control.stopped.load(Ordering::Acquire) {
                return false;
            }
            match decision.recv_timeout(Duration::from_millis(10)) {
                Ok(rate) => break rate,
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        };
        report.log(self, false);
        if rate != config.rate {
            encoder.set_rate(rate);
            config.rate = rate;
        }
        self.encoder = encoder;
        self.converter = converter;
        self.config = config;
        tracing::info!(
            width = config.width,
            height = config.height,
            fps = rate.fps,
            bitrate = rate.bitrate_bps,
            "screen share: output reconfigured on live source"
        );
        true
    }

    /// Steps until the capture is dropped (`None`) or ends on its own; its
    /// last `video: pipeline report` goes out either way.
    fn run(mut self, control: &Control, sink: &dyn CaptureSink) -> Option<CaptureEnd> {
        let mut report = Report::new();
        let end = self.steps(control, sink, &mut report);
        report.log(&self, true);
        end
    }

    fn steps(
        &mut self,
        control: &Control,
        sink: &dyn CaptureSink,
        report: &mut Report,
    ) -> Option<CaptureEnd> {
        let epoch = Instant::now();
        let epoch_100ns = gpu::qpc_now_100ns();
        // The capture's clock in Unix time: a frame's capture time is this
        // plus its timestamp, on the clock the share signs frames with.
        let epoch_unix_us = hub_core::time::unix_now_ms()
            .unwrap_or(0)
            .saturating_mul(1_000);
        let mut rate = self.config.rate;
        let mut pump = Pump::new(rate.fps);
        let mut out = Out {
            epoch_unix_us,
            window: Counts::default(),
            asked: VecDeque::new(),
            last_timestamp_us: None,
        };
        let mut ring = ReadbackRing::new(READBACK_SLOTS);
        let mut picture = Nv12::default();
        let mut deadline = Instant::now();
        let mut steps = 0_u64;
        let mut window_at = Instant::now();
        loop {
            if control.stopped.load(Ordering::Acquire) {
                return None;
            }
            match self.requests.try_recv() {
                Ok(Change::Resize(request)) => {
                    if self.resize(request, control, report) {
                        rate = self.config.rate;
                        pump = Pump::new(rate.fps);
                        ring = ReadbackRing::new(READBACK_SLOTS);
                        picture = Nv12::default();
                        out.asked.clear();
                        out.window = Counts::default();
                        steps = 0;
                        window_at = Instant::now();
                    }
                    deadline = Instant::now();
                    continue;
                }
                Ok(Change::MakeWay(done)) => {
                    let now_ms = u64::try_from(epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
                    self.sources.give_up_crop(now_ms);
                    let _ = done.send(());
                }
                Err(_) => {}
            }
            #[cfg(test)]
            control.steps.fetch_add(1, Ordering::Relaxed);
            let started = Instant::now();
            self.preview.read(&self.gpu, control);
            let late = started > deadline + Duration::from_micros(pump.interval_us());
            if let Some(next) = control.rate.lock_unpoisoned().take()
                && next != rate
            {
                rate = next;
                tracing::info!(
                    fps = rate.fps,
                    bitrate = rate.bitrate_bps,
                    "video: capture applying live target"
                );
                self.config.rate = next;
                pump.set_fps(rate.fps);
                self.encoder.set_rate(rate);
            }
            if control.keyframe.swap(false, Ordering::AcqRel) {
                pump.request_keyframe(KeyframeCause::Share);
            }
            let now = Instant::now();
            let now_us = u64::try_from(now.duration_since(epoch).as_micros()).unwrap_or(u64::MAX);
            let fresh = match self.sources.poll(&self.gpu, now_us / 1_000) {
                Ok(fresh) => fresh,
                Err(end) => return Some(end),
            };
            report.counters.time(Stage::Poll, micros_since(now));
            if std::mem::take(&mut self.sources.cover_changed) {
                report.counters.cover_changed();
            }
            if fresh {
                control.captured.fetch_add(1, Ordering::Relaxed);
                out.window.captured += 1;
                report.counters.captured();
            }
            if self.sources.cropping() && matches!(self.target, Target::Window(_)) {
                control.cropped.fetch_add(1, Ordering::Relaxed);
                out.window.cropped += 1;
            }
            report.counters.step(self.sources.way_used(), late);
            let textures = self.encoder.takes_textures();
            // A picture read back (converted a step or two ago) is encoded
            // first, so the ring never fills.
            if !textures
                && let Err(error) = self.read_back(
                    &mut ring,
                    &mut picture,
                    control,
                    sink,
                    &mut pump,
                    &mut out,
                    report,
                )
            {
                tracing::warn!(%error, "screen share: a native frame failed");
                return Some(CaptureEnd::Failed);
            }
            let have_last = self.sources.has_picture();
            let step = pump.step(now_us, fresh, have_last, sink.pressured());
            let (keyframe, repeat) = match step {
                Step::Fresh { keyframe } => (keyframe, false),
                Step::Repeat { keyframe } => (keyframe, true),
                Step::Drop { pressure } => {
                    report.counters.dropped(pressure);
                    self.finish_step(&mut steps, started, &mut window_at, sink, report, &mut out);
                    sleep_until_next(&mut deadline, pump.interval_us());
                    continue;
                }
                Step::Idle => {
                    self.finish_step(&mut steps, started, &mut window_at, sink, report, &mut out);
                    sleep_until_next(&mut deadline, pump.interval_us());
                    continue;
                }
            };
            // A new picture carries the time it was presented; a repeat the step's.
            let presented = fresh
                .then(|| picture_time_us(now_us, epoch_100ns, self.sources.presented_100ns))
                .flatten()
                .unwrap_or(now_us);
            let timestamp_us = out.next_timestamp(presented);
            let tag = Tag {
                timestamp_us,
                keyframe,
                repeat,
            };
            match self.convert(&mut report.counters, control) {
                Ok(false) => pump.missed(keyframe),
                Ok(true) if textures => {
                    let at = Instant::now();
                    let encoded = self.encoder.encode(
                        Input::Texture(self.converter.output()),
                        tag.timestamp_us,
                        tag.keyframe.is_some(),
                    );
                    report.counters.time(Stage::Encode, micros_since(at));
                    match encoded {
                        // The encoder failed and the next one reads memory:
                        // this texture was not encoded, its keyframe waits.
                        Ok(_) if !self.encoder.takes_textures() => pump.missed(tag.keyframe),
                        Ok(frames) => out.deliver(tag, frames, control, sink, &mut pump, report),
                        Err(error) => {
                            tracing::warn!(%error, "screen share: a native frame failed");
                            return Some(CaptureEnd::Failed);
                        }
                    }
                }
                Ok(true) => {
                    let (slot, dropped) = ring.submit(tag);
                    if let Some(dropped) = dropped {
                        // Never read: a keyframe asked for waits for the next step.
                        pump.missed(dropped.keyframe);
                    }
                    self.converter.submit(&self.gpu, slot);
                }
                Err(error) => {
                    tracing::warn!(%error, "screen share: a native frame failed");
                    return Some(CaptureEnd::Failed);
                }
            }
            self.finish_step(&mut steps, started, &mut window_at, sink, report, &mut out);
            sleep_until_next(&mut deadline, pump.interval_us());
        }
    }

    /// Counts a step that is over and sends the stats of a window that ended.
    fn finish_step(
        &self,
        steps: &mut u64,
        started: Instant,
        window_at: &mut Instant,
        sink: &dyn CaptureSink,
        report: &mut Report,
        out: &mut Out,
    ) {
        *steps += 1;
        report.counters.time(Stage::Step, micros_since(started));
        if window_at.elapsed() >= STATS_EVERY {
            sink.stats(self.stats(out.window, *steps, window_at.elapsed()));
            if report.log(self, false) {
                sink.capture_limited();
            }
            out.window = Counts::default();
            *steps = 0;
            *window_at = Instant::now();
        }
    }

    /// Reads the oldest picture of `ring` back, if the GPU finished it (or
    /// must, the ring being full), and encodes it.
    #[allow(clippy::too_many_arguments)]
    fn read_back(
        &mut self,
        ring: &mut ReadbackRing<Tag>,
        picture: &mut Nv12,
        control: &Control,
        sink: &dyn CaptureSink,
        pump: &mut Pump,
        out: &mut Out,
        report: &mut Report,
    ) -> windows::core::Result<()> {
        // Every picture the GPU finished, oldest first, so the ring never
        // grows by itself; only a full ring waits for its oldest.
        while let Some((slot, wait, tag)) = ring.oldest() {
            if pump.broken() && tag.keyframe.is_none() {
                // The share would turn it back: not read, not encoded.
                ring.read();
                continue;
            }
            let at = Instant::now();
            if !self.converter.read(&self.gpu, slot, wait, picture)? {
                return Ok(());
            }
            report.counters.time(Stage::Read, micros_since(at));
            let Some(tag) = ring.read() else {
                return Ok(());
            };
            let at = Instant::now();
            let frames = self.encoder.encode(
                Input::Memory(picture),
                tag.timestamp_us,
                tag.keyframe.is_some(),
            )?;
            report.counters.time(Stage::Encode, micros_since(at));
            out.deliver(tag, frames, control, sink, pump, report);
        }
        Ok(())
    }

    /// The numbers of a stats window of `steps` steps over `elapsed`.
    fn stats(&self, window: Counts, steps: u64, elapsed: Duration) -> NativeStats {
        let count = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
        NativeStats {
            window_ms: u32::try_from(elapsed.as_millis()).unwrap_or(u32::MAX),
            captured: count(window.captured),
            encoded: count(window.encoded),
            repeated: count(window.repeated),
            sent: count(window.sent),
            way: way_of(self.target, window.cropped, steps),
            hardware: self.encoder.hardware(),
        }
    }

    /// Crops, scales and converts the current picture on the GPU: `false`
    /// when there is no picture yet.
    fn convert(
        &mut self,
        counters: &mut PipelineCounters,
        control: &Control,
    ) -> windows::core::Result<bool> {
        let Some((texture, rect, rotation)) = self.sources.picture(&self.gpu)? else {
            return Ok(false);
        };
        let at = Instant::now();
        if !self
            .converter
            .convert(&self.gpu, &texture, rect, rotation)?
        {
            return Ok(false);
        }
        self.preview
            .submit(&self.gpu, control, &texture, rect, rotation);
        counters.time(Stage::Convert, micros_since(at));
        Ok(true)
    }
}

/// What a picture handed to the encoder was: its time, and whether it is a
/// keyframe asked for or the last picture again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tag {
    timestamp_us: u64,
    keyframe: Option<KeyframeCause>,
    repeat: bool,
}

/// How long ago a new picture may have been presented and still carry its
/// own time; older (a source that held it back) carries the step's.
const MAX_PICTURE_AGE_US: u64 = 200_000;

/// The capture-clock time of a picture presented at `presented_100ns` (on
/// the performance counter), read at step `now_us`; the capture's clock
/// started at `epoch_100ns` on the same counter. `None` without the times,
/// or for a picture older than [`MAX_PICTURE_AGE_US`].
fn picture_time_us(
    now_us: u64,
    epoch_100ns: Option<i64>,
    presented_100ns: Option<i64>,
) -> Option<u64> {
    let since_epoch = presented_100ns?.checked_sub(epoch_100ns?)?;
    let at_us = u64::try_from(since_epoch / 10).ok()?;
    (at_us <= now_us && now_us - at_us <= MAX_PICTURE_AGE_US).then_some(at_us)
}

/// Sleeps until the next step: `interval_us` after the last one's time; a
/// step late by more than one interval moves the schedule on, no catching up.
fn sleep_until_next(deadline: &mut Instant, interval_us: u64) {
    let interval = Duration::from_micros(interval_us);
    *deadline += interval;
    let now = Instant::now();
    if *deadline + interval < now {
        *deadline = now + interval;
    }
    thread::sleep(deadline.saturating_duration_since(now));
}

/// Where encoded frames go, and what the capture counts of them.
struct Out {
    epoch_unix_us: u64,
    window: Counts,
    /// Why each keyframe handed to the encoder was asked for, oldest first:
    /// an asynchronous encoder hands it back a step or two later.
    asked: VecDeque<KeyframeCause>,
    last_timestamp_us: Option<u64>,
}

impl Out {
    /// `at_us`, or just past the last timestamp: each picture's is later
    /// than the one before.
    fn next_timestamp(&mut self, at_us: u64) -> u64 {
        let next = self
            .last_timestamp_us
            .map_or(at_us, |last| at_us.max(last + 1));
        self.last_timestamp_us = Some(next);
        next
    }

    /// Hands what the encoder made of the picture `tag` names to the share.
    fn deliver(
        &mut self,
        tag: Tag,
        frames: Vec<NativeFrame>,
        control: &Control,
        sink: &dyn CaptureSink,
        pump: &mut Pump,
        report: &mut Report,
    ) {
        if let Some(cause) = tag.keyframe {
            self.asked.push_back(cause);
        }
        // Counted as encoded when handed in: an asynchronous encoder hands
        // its frame back a step or two later.
        control.encoded.fetch_add(1, Ordering::Relaxed);
        self.window.encoded += 1;
        report.counters.encoded(tag.repeat);
        if tag.repeat {
            control.repeated.fetch_add(1, Ordering::Relaxed);
            self.window.repeated += 1;
        }
        let pushing = Instant::now();
        for mut frame in frames {
            frame.capture_unix_us = self.epoch_unix_us.saturating_add(frame.timestamp_us);
            let bytes = frame.payload.len();
            let made = frame
                .keyframe
                .then(|| self.asked.pop_front().unwrap_or(KeyframeCause::Encoder));
            match sink.video(frame) {
                FrameVerdict::Taken => {
                    pump.taken();
                    control.sent.fetch_add(1, Ordering::Relaxed);
                    self.window.sent += 1;
                    report.counters.sent(bytes, made);
                }
                FrameVerdict::KeyframeNext => {
                    report.counters.refused();
                    pump.refused();
                }
            }
        }
        report.counters.time(Stage::Push, micros_since(pushing));
    }
}

/// Microseconds since `at`.
fn micros_since(at: Instant) -> u64 {
    u64::try_from(at.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// A capture's `video: pipeline report`: its counters and when its window
/// started.
struct Report {
    counters: PipelineCounters,
    since: Instant,
}

impl Report {
    fn new() -> Self {
        Self {
            counters: PipelineCounters::default(),
            since: Instant::now(),
        }
    }

    /// Logs the window that ends now; the next one starts.
    fn log(&mut self, setup: &Setup, final_report: bool) -> bool {
        let window_ms = u32::try_from(self.since.elapsed().as_millis()).unwrap_or(u32::MAX);
        let shape = PipelineShape {
            final_report,
            source: match setup.target {
                Target::Monitor(_) => "monitor",
                Target::Window(_) => "window",
            },
            encoder: if setup.encoder.hardware() {
                "hardware"
            } else {
                "software"
            },
            width: setup.config.width,
            height: setup.config.height,
            target_bps: setup.config.rate.bitrate_bps,
            target_fps: setup.config.rate.fps,
            gpu_priority_raised: setup.gpu.priority_raised,
        };
        let report = self.counters.take(window_ms, shape);
        report.log();
        self.since = Instant::now();
        report.local_overrun()
    }
}

/// A capture's source or sources, and the way each step is taken.
struct Sources {
    target: Target,
    duplicator: Option<Duplicator>,
    /// Since when the duplication has been lost.
    lost_since: Option<Instant>,
    window: Option<WindowSource>,
    selector: WaySelector,
    /// The way of the last step that had one: the picture shown.
    way: Option<Way>,
    monitors: Vec<Monitor>,
    monitors_at: Instant,
    /// The window that covered the shared one at the last step.
    coverer: Option<isize>,
    /// Whether the shared window turned covered or clear since the report
    /// last read it.
    cover_changed: bool,
    /// The step shows the crop's last picture while the window's own capture
    /// starts.
    holding: bool,
    /// Since when it has wanted to hold the crop's picture.
    holding_since: Option<Instant>,
    /// When this step's new picture was presented, on the performance
    /// counter in 100 ns units, where the source said.
    presented_100ns: Option<i64>,
}

impl Sources {
    fn new(gpu: &Gpu, target: Target) -> Self {
        Self {
            target,
            duplicator: None,
            lost_since: None,
            window: None,
            selector: WaySelector::default(),
            way: None,
            monitors: gpu.monitors(),
            monitors_at: Instant::now(),
            coverer: None,
            cover_changed: false,
            holding: false,
            holding_since: None,
            presented_100ns: None,
        }
    }

    /// Makes the first source, so a capture that cannot run fails to start.
    fn prepare(&mut self, gpu: &Gpu) -> windows::core::Result<()> {
        match self.target {
            Target::Monitor(monitor) => {
                let monitor = self.current_monitor(monitor);
                self.duplicator = Some(Duplicator::new(gpu, monitor).inspect_err(|error| tracing::warn!(%error, adapter = monitor.adapter, output = monitor.output, "screen share: DXGI monitor duplication setup failed"))?);
                Ok(())
            }
            Target::Window(window) => {
                // The window's own capture first: the crop takes over once it settled.
                self.window = Some(WindowSource::new(gpu, HWND(window as *mut _)).inspect_err(|error| tracing::warn!(%error, "screen share: Windows Graphics Capture setup failed"))?);
                Ok(())
            }
        }
    }

    /// `monitor` as the layout has it now (its coordinates may have moved).
    fn current_monitor(&self, monitor: Monitor) -> Monitor {
        self.monitors
            .iter()
            .copied()
            .find(|each| each.output == monitor.output && each.adapter == monitor.adapter)
            .unwrap_or(monitor)
    }

    fn cropping(&self) -> bool {
        matches!(self.way, Some(Way::Crop { .. }))
    }

    /// How this step's picture is taken, for the report.
    fn way_used(&self) -> WayUsed {
        match (self.target, self.way) {
            (_, None) => WayUsed::None,
            (Target::Window(_), Some(_)) if self.holding => WayUsed::Held,
            (Target::Monitor(_), Some(_)) => WayUsed::Monitor,
            (Target::Window(_), Some(Way::Crop { .. })) => WayUsed::Crop,
            (Target::Window(_), Some(Way::Window { .. })) => WayUsed::Window,
        }
    }

    /// Notes and logs a change of what covers the shared window.
    fn note_cover(&mut self, coverer: Option<isize>) {
        if coverer.is_some() == self.coverer.is_some() {
            self.coverer = coverer;
            return;
        }
        self.coverer = coverer;
        self.cover_changed = true;
        match coverer {
            Some(window) => {
                let (class, program) = super::sources::describe(window);
                tracing::info!(class, program, "video: shared window covered");
            }
            None => tracing::info!("video: shared window clear"),
        }
    }

    fn has_picture(&self) -> bool {
        match self.way {
            Some(Way::Crop { .. }) => self
                .duplicator
                .as_ref()
                .is_some_and(Duplicator::has_picture),
            Some(Way::Window { .. }) => self
                .window
                .as_ref()
                .is_some_and(|window| window.picture().is_some()),
            None => false,
        }
    }

    /// Takes the step at `now_ms`: whether a new picture came.
    fn poll(&mut self, gpu: &Gpu, now_ms: u64) -> Result<bool, CaptureEnd> {
        self.presented_100ns = None;
        if self.monitors_at.elapsed() >= MONITORS_EVERY {
            self.monitors = gpu.monitors();
            self.monitors_at = Instant::now();
        }
        let way = match self.target {
            Target::Monitor(monitor) => {
                let monitor = self.current_monitor(monitor);
                let full = Rect::new(0, 0, monitor.desktop.width(), monitor.desktop.height());
                Some(Way::Crop {
                    monitor,
                    rect: full,
                })
            }
            Target::Window(window) => {
                let geometry = super::sources::geometry(window).ok_or(CaptureEnd::SourceClosed)?;
                self.note_cover(geometry.coverer);
                self.selector.way(geometry, &self.monitors, now_ms)
            }
        };
        let Some(way) = way else {
            // Minimized: the last picture stays.
            return Ok(false);
        };
        let switched = self
            .way
            .is_none_or(|before| std::mem::discriminant(&before) != std::mem::discriminant(&way));
        let window_target = matches!(self.target, Target::Window(_));
        self.holding = false;
        match way {
            Way::Window { .. } => {
                let fresh = self.poll_window(gpu)?;
                if self.hold_crop() {
                    return Ok(false);
                }
                self.way = Some(way);
                Ok(fresh || switched)
            }
            Way::Crop { monitor, rect } => match self.poll_crop(gpu, monitor, rect) {
                // The crop shows only once its duplication has an image; until
                // then a window keeps its own capture, so no step goes blank.
                Some(fresh)
                    if self
                        .duplicator
                        .as_ref()
                        .is_some_and(Duplicator::has_picture) =>
                {
                    if window_target {
                        match self.window.as_mut() {
                            // Without a border to show, the window's capture
                            // stands by, so a switch back is instant.
                            Some(window) if window.borderless() => window.stand_by(),
                            // The crop runs alone: no window capture, no border.
                            _ => self.window = None,
                        }
                    }
                    self.way = Some(way);
                    Ok(fresh || switched)
                }
                Some(_) if !window_target => Ok(false),
                None if !window_target => Err(CaptureEnd::Failed),
                waiting_or_failed => {
                    if waiting_or_failed.is_none() {
                        // It cannot run: not tried again for a while.
                        self.selector.crop_failed(now_ms);
                    }
                    let fresh = self.poll_window(gpu)?;
                    if self.hold_crop() {
                        return Ok(false);
                    }
                    if let Some(window_way) = self.selector_window_rect(way) {
                        self.way = Some(window_way);
                    }
                    Ok(fresh)
                }
            },
        }
    }

    /// Lets go of the monitor's duplication at `now_ms`: the window goes on
    /// through its own capture, and tries the crop again later, as after one
    /// that could not run.
    fn give_up_crop(&mut self, now_ms: u64) {
        self.duplicator = None;
        self.lost_since = None;
        self.selector.crop_failed(now_ms);
    }

    /// Whether this step keeps the crop's last picture while the window's
    /// own capture has none yet (`select::holds_crop`).
    fn hold_crop(&mut self) -> bool {
        let window_has_picture = self
            .window
            .as_ref()
            .is_some_and(|window| window.picture().is_some());
        let crop_has_picture = self
            .duplicator
            .as_ref()
            .is_some_and(Duplicator::has_picture);
        let wanted = holds_crop(self.way, window_has_picture, crop_has_picture);
        if !wanted {
            self.holding_since = None;
            return false;
        }
        let held_for = self
            .holding_since
            .get_or_insert_with(Instant::now)
            .elapsed();
        // A window capture that brings no picture for as long as a lost
        // duplication may stay unmade: no picture rather than an old one.
        self.holding = held_for < LOST_FOR;
        self.holding
    }

    /// The window way's crop for a step whose crop failed.
    fn selector_window_rect(&self, way: Way) -> Option<Way> {
        let Target::Window(window) = self.target else {
            return None;
        };
        let geometry = super::sources::geometry(window)?;
        let rect = geometry
            .client
            .clamped(geometry.frame)
            .relative_to(geometry.frame);
        matches!(way, Way::Crop { .. }).then_some(Way::Window {
            rect: super::select::even(rect),
        })
    }

    /// Polls `monitor`'s duplication for `rect`: whether a new picture came;
    /// `None` when it cannot run (lost for too long, or not made).
    fn poll_crop(&mut self, gpu: &Gpu, monitor: Monitor, rect: Rect) -> Option<bool> {
        if self
            .duplicator
            .as_ref()
            .is_some_and(|duplicator| duplicator.monitor.output != monitor.output)
        {
            self.duplicator = None;
        }
        if self.duplicator.is_none() {
            match Duplicator::new(gpu, monitor) {
                Ok(duplicator) => {
                    self.duplicator = Some(duplicator);
                    self.lost_since = None;
                }
                Err(_) => return self.still_lost(),
            }
        }
        let duplicator = self.duplicator.as_mut()?;
        match duplicator.poll(gpu, rect) {
            Ok(polled) => {
                self.lost_since = None;
                self.presented_100ns = polled.presented_100ns.or(self.presented_100ns);
                Some(polled.fresh)
            }
            Err(error) => {
                if !gpu::access_lost(&error) {
                    tracing::debug!(%error, "screen share: a duplicated frame failed");
                }
                self.duplicator = None;
                self.still_lost()
            }
        }
    }

    /// A lost duplication: `Some(false)` while it may still come back,
    /// `None` once it was lost for [`LOST_FOR`].
    fn still_lost(&mut self) -> Option<bool> {
        let since = *self.lost_since.get_or_insert_with(Instant::now);
        (since.elapsed() < LOST_FOR).then_some(false)
    }

    /// Polls the window's own capture, making it first if needed: whether a
    /// new picture came.
    fn poll_window(&mut self, gpu: &Gpu) -> Result<bool, CaptureEnd> {
        let Target::Window(window) = self.target else {
            return Err(CaptureEnd::Failed);
        };
        if self.window.is_none() {
            match WindowSource::new(gpu, HWND(window as *mut _)) {
                Ok(source) => self.window = Some(source),
                Err(error) => {
                    tracing::warn!(%error, "screen share: the window capture did not start");
                    return Err(CaptureEnd::Failed);
                }
            }
        }
        let Some(source) = self.window.as_mut() else {
            return Err(CaptureEnd::Failed);
        };
        source
            .poll(gpu)
            .map(|polled| {
                self.presented_100ns = polled.presented_100ns.or(self.presented_100ns);
                polled.fresh
            })
            .map_err(|error| {
                tracing::warn!(%error, "screen share: a window frame failed");
                CaptureEnd::Failed
            })
    }

    /// The picture of the way in use, the part of it that is shared, and how
    /// it is turned: a whole screen is all of its duplicated image, in the
    /// monitor's native orientation.
    fn picture(
        &mut self,
        gpu: &Gpu,
    ) -> windows::core::Result<Option<(ID3D11Texture2D, Rect, Rotation)>> {
        let whole_screen = matches!(self.target, Target::Monitor(_));
        match self.way {
            Some(Way::Crop { rect, monitor }) => match self.duplicator.as_mut() {
                Some(duplicator) => Ok(duplicator.picture(gpu)?.map(|texture| {
                    if whole_screen {
                        let (width, height) = gpu::texture_size(&texture);
                        let all = Rect::new(0, 0, width as i32, height as i32);
                        (texture, all, monitor.rotation)
                    } else {
                        (texture, rect, Rotation::None)
                    }
                })),
                None => Ok(None),
            },
            Some(Way::Window { rect }) => Ok(self
                .window
                .as_ref()
                .and_then(WindowSource::picture)
                .map(|texture| (texture, rect, Rotation::None))),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_demand_coalesces_and_never_returns_an_old_picture() {
        let control = Control::default();
        let now = Instant::now();
        assert!(control.take_preview(now).is_none());
        assert!(control.take_preview(now).is_none());
        assert!(control.preview_wanted.swap(false, Ordering::Relaxed));
        assert!(!control.preview_wanted.load(Ordering::Relaxed));
        *control.preview.lock_unpoisoned() = Some((now, vec![42]));
        assert_eq!(control.take_preview(now), Some(vec![42]));
        assert_eq!(control.take_preview(now), None);
        *control.preview.lock_unpoisoned() = Some((now, vec![43]));
        assert_eq!(control.take_preview(now + Duration::from_secs(3)), None);
    }

    #[test]
    fn a_picture_carries_its_presented_time_on_the_capture_clock() {
        // Presented 5 ms before a step at 1 s, on a counter that read 2 s at the epoch.
        let epoch = Some(20_000_000);
        assert_eq!(
            picture_time_us(1_000_000, epoch, Some(20_000_000 + 9_950_000)),
            Some(995_000)
        );
        // No times, a time before the epoch, after the step or too old: none.
        assert_eq!(picture_time_us(1_000_000, None, Some(1)), None);
        assert_eq!(picture_time_us(1_000_000, epoch, None), None);
        assert_eq!(picture_time_us(1_000_000, epoch, Some(1)), None);
        assert_eq!(
            picture_time_us(1_000_000, epoch, Some(20_000_000 + 10_000_010)),
            None
        );
        assert_eq!(
            picture_time_us(1_000_000, epoch, Some(20_000_000 + 7_990_000)),
            None
        );
    }

    #[test]
    fn timestamps_always_move_forward() {
        let mut out = Out {
            epoch_unix_us: 0,
            window: Counts::default(),
            asked: VecDeque::new(),
            last_timestamp_us: None,
        };
        assert_eq!(out.next_timestamp(1_000), 1_000);
        // A picture presented before the last repeat's step time still moves on.
        assert_eq!(out.next_timestamp(900), 1_001);
        assert_eq!(out.next_timestamp(2_000), 2_000);
    }

    #[test]
    fn a_window_counts_as_cropped_when_most_steps_were() {
        let window = Target::Window(1);
        assert_eq!(way_of(window, 31, 60), NativeWay::Crop);
        assert_eq!(way_of(window, 30, 60), NativeWay::Window);
        assert_eq!(way_of(window, 0, 0), NativeWay::Window);
        let monitor = Target::Monitor(Monitor {
            output: 0,
            adapter: 0,
            desktop: Rect::new(0, 0, 10, 10),
            rotation: Rotation::None,
        });
        assert_eq!(way_of(monitor, 0, 60), NativeWay::Monitor);
    }
}
