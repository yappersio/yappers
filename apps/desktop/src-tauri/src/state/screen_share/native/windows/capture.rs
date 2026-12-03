//! One native capture on Windows: a thread of its own that steps at the
//! share's frame rate ([`Pump`]), takes the newest picture of its source,
//! crops, scales and converts it on the GPU, and hands it to the encoder;
//! what the encoder makes goes to the capture's sink.
//!
//! - A monitor is captured with Desktop Duplication, the pointer drawn in.
//! - A window is captured the way [`WaySelector`] picks each step: its
//!   monitor cropped to its client area while nothing covers it, else its own
//!   Windows Graphics Capture. Only the way in use runs: a window capture
//!   (whose yellow border Windows 10 always draws) is closed while the crop
//!   is used. A minimized window keeps its last picture.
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
    CaptureConfig, CaptureEnd, CaptureFailure, CaptureSink, FrameVerdict, NativeFrame, NativeStats,
    NativeWay, RateTargets, RunningCapture,
    report::{KeyframeCause, PipelineCounters, PipelineShape, Stage, WayUsed},
};
use super::gpu::{self, Converter, Duplicator, Gpu, Nv12, WindowSource};
use super::pump::{Pump, Step};
use super::select::{Monitor, Rect, Rotation, Way, WaySelector};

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
    /// Encodes `picture`, captured at `timestamp_us`, as a keyframe if asked.
    fn encode(
        &mut self,
        picture: &Nv12,
        timestamp_us: u64,
        keyframe: bool,
    ) -> windows::core::Result<Vec<NativeFrame>>;
    /// Aims at `rate` from the next picture on.
    fn set_rate(&mut self, rate: RateTargets);
    /// Whether the GPU's encoder runs (else the software one).
    fn hardware(&self) -> bool {
        false
    }
}

/// Makes a capture's encoder on its thread, for its device and size.
pub(crate) type EncoderFactory =
    Box<dyn FnOnce(&Gpu, CaptureConfig) -> windows::core::Result<Box<dyn Encode>> + Send>;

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
    keyframe: AtomicBool,
    rate: Mutex<Option<RateTargets>>,
    captured: AtomicU64,
    encoded: AtomicU64,
    repeated: AtomicU64,
    sent: AtomicU64,
    cropped: AtomicU64,
}

impl Control {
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
}

impl WinCapture {
    #[cfg(test)]
    pub(crate) fn control(&self) -> Arc<Control> {
        Arc::clone(&self.control)
    }
}

impl RunningCapture for WinCapture {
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
    let shared = Arc::clone(&control);
    thread::Builder::new()
        .name("share-capture".into())
        .spawn(move || {
            // Windows Graphics Capture and Media Foundation on this thread: COM's
            // multithreaded apartment, joined here rather than assumed.
            let _com = Mta::join();
            let setup = Setup::new(target, config, encoder);
            match setup {
                Ok(setup) => {
                    let _ = ready.send(Ok(()));
                    let end = setup.run(&shared, sink.as_ref());
                    if let Some(end) = end {
                        sink.ended(end);
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "screen share: the native capture did not start");
                    let _ = ready.send(Err(CaptureFailure::Failed));
                }
            }
        })
        .map_err(|_| CaptureFailure::Failed)?;
    started
        .recv()
        .unwrap_or(Err(CaptureFailure::Failed))
        .map(|()| WinCapture { control })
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

/// Everything a capture's thread holds.
struct Setup {
    target: Target,
    config: CaptureConfig,
    gpu: Gpu,
    converter: Converter,
    encoder: Box<dyn Encode>,
    sources: Sources,
}

impl Setup {
    fn new(
        target: Target,
        config: CaptureConfig,
        encoder: EncoderFactory,
    ) -> windows::core::Result<Self> {
        let gpu = Gpu::on_adapter(adapter_of(target))?;
        let converter = Converter::new(&gpu, u32::from(config.width), u32::from(config.height))?;
        let encoder = encoder(&gpu, config)?;
        let mut sources = Sources::new(&gpu, target);
        // A monitor that cannot be duplicated, or a window that can be
        // captured neither way, does not start.
        sources.prepare(&gpu)?;
        Ok(Self {
            target,
            config,
            gpu,
            converter,
            encoder,
            sources,
        })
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
        // The capture's clock in Unix time: a frame's capture time is this
        // plus its timestamp, on the clock the share signs frames with.
        let epoch_unix_us = hub_core::time::unix_now_ms()
            .unwrap_or(0)
            .saturating_mul(1_000);
        let mut rate = self.config.rate;
        let mut pump = Pump::new(rate.fps);
        let mut picture = Nv12::default();
        let mut deadline = Instant::now();
        let mut window = Counts::default();
        let mut steps = 0_u64;
        let mut window_at = Instant::now();
        // Why each keyframe handed to the encoder was asked for, oldest
        // first: an asynchronous encoder hands it back a step or two later.
        let mut asked = VecDeque::new();
        let mut cause = Some(KeyframeCause::Start);
        loop {
            if control.stopped.load(Ordering::Acquire) {
                return None;
            }
            let started = Instant::now();
            let late = started > deadline + Duration::from_micros(pump.interval_us());
            if let Some(next) = control.rate.lock_unpoisoned().take()
                && next != rate
            {
                rate = next;
                pump.set_fps(rate.fps);
                self.encoder.set_rate(rate);
            }
            if control.keyframe.swap(false, Ordering::AcqRel) {
                pump.request_keyframe();
                cause.get_or_insert(KeyframeCause::Share);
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
                window.captured += 1;
                report.counters.captured();
            }
            if self.sources.cropping() && matches!(self.target, Target::Window(_)) {
                control.cropped.fetch_add(1, Ordering::Relaxed);
                window.cropped += 1;
            }
            report.counters.step(self.sources.way_used(), late);
            let have_last = self.sources.has_picture();
            let step = pump.step(now_us, fresh, have_last);
            let keyframe = match step {
                Step::Fresh { keyframe } | Step::Repeat { keyframe } => Some(keyframe),
                Step::Idle => None,
            };
            if let Some(keyframe) = keyframe {
                match self.encode(&mut picture, now_us, keyframe, &mut report.counters) {
                    // No picture yet: a keyframe asked for waits for the next step.
                    Ok(None) => pump.missed(keyframe),
                    Ok(Some(frames)) => {
                        if keyframe {
                            asked.push_back(cause.take().unwrap_or(KeyframeCause::Share));
                        }
                        // Counted as encoded when handed in: an asynchronous
                        // encoder hands its frame back a step or two later.
                        control.encoded.fetch_add(1, Ordering::Relaxed);
                        window.encoded += 1;
                        let repeat = matches!(step, Step::Repeat { .. });
                        report.counters.encoded(repeat);
                        if repeat {
                            control.repeated.fetch_add(1, Ordering::Relaxed);
                            window.repeated += 1;
                        }
                        let pushing = Instant::now();
                        for mut frame in frames {
                            frame.capture_unix_us =
                                epoch_unix_us.saturating_add(frame.timestamp_us);
                            let bytes = frame.payload.len();
                            let made = frame
                                .keyframe
                                .then(|| asked.pop_front().unwrap_or(KeyframeCause::Encoder));
                            match sink.video(frame) {
                                FrameVerdict::Taken => {
                                    control.sent.fetch_add(1, Ordering::Relaxed);
                                    window.sent += 1;
                                    report.counters.sent(bytes, made);
                                }
                                FrameVerdict::KeyframeNext => {
                                    report.counters.refused();
                                    pump.request_keyframe();
                                    cause.get_or_insert(KeyframeCause::Refusal);
                                }
                            }
                        }
                        report.counters.time(Stage::Push, micros_since(pushing));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "screen share: a native frame failed");
                        return Some(CaptureEnd::Failed);
                    }
                }
            }
            steps += 1;
            report.counters.time(Stage::Step, micros_since(started));
            if window_at.elapsed() >= STATS_EVERY {
                sink.stats(self.stats(window, steps, window_at.elapsed()));
                report.log(self, false);
                window = Counts::default();
                steps = 0;
                window_at = Instant::now();
            }
            let interval = Duration::from_micros(pump.interval_us());
            deadline += interval;
            let now = Instant::now();
            if deadline + interval < now {
                // Late by more than a step: the schedule moves on, no catching up.
                deadline = now + interval;
            }
            thread::sleep(deadline.saturating_duration_since(now));
        }
    }

    /// Converts the current picture and encodes it: what the encoder hands
    /// back now; `None` when there is no picture yet.
    fn encode(
        &mut self,
        picture: &mut Nv12,
        timestamp_us: u64,
        keyframe: bool,
        counters: &mut PipelineCounters,
    ) -> windows::core::Result<Option<Vec<NativeFrame>>> {
        let Some((texture, rect, rotation)) = self.sources.picture(&self.gpu)? else {
            return Ok(None);
        };
        let at = Instant::now();
        self.converter
            .convert(&self.gpu, &texture, rect, rotation)?;
        counters.time(Stage::Convert, micros_since(at));
        let at = Instant::now();
        self.converter.read(&self.gpu, picture)?;
        counters.time(Stage::Read, micros_since(at));
        let at = Instant::now();
        let frames = self.encoder.encode(picture, timestamp_us, keyframe)?;
        counters.time(Stage::Encode, micros_since(at));
        Ok(Some(frames))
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
    fn log(&mut self, setup: &Setup, final_report: bool) {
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
        };
        self.counters.take(window_ms, shape).log();
        self.since = Instant::now();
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
        }
    }

    /// Makes the first source, so a capture that cannot run fails to start.
    fn prepare(&mut self, gpu: &Gpu) -> windows::core::Result<()> {
        match self.target {
            Target::Monitor(monitor) => {
                let monitor = self.current_monitor(monitor);
                self.duplicator = Some(Duplicator::new(gpu, monitor)?);
                Ok(())
            }
            Target::Window(window) => {
                // The window's own capture first: the crop takes over once it settled.
                self.window = Some(WindowSource::new(gpu, HWND(window as *mut _))?);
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
        match way {
            Way::Window { .. } => {
                let fresh = self.poll_window(gpu)?;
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
                        // The crop runs alone: no window capture, no border.
                        self.window = None;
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
                    if let Some(window_way) = self.selector_window_rect(way) {
                        self.way = Some(window_way);
                    }
                    Ok(fresh)
                }
            },
        }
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
            .map(|polled| polled.fresh)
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
