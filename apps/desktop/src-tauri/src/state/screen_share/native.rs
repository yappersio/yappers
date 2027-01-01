//! The native screen capture on macOS (T13, SS8) and Windows (owner
//! 2026-11-21; `docs/design/screen-share.md`, "Capture: webview or native").
//! On Windows the webview's capture follows a windowed game badly, so Rust
//! captures and encodes there too (`windows.rs`): the app's own picker lists
//! the sources and its choice is handed in with the start, Desktop
//! Duplication and Windows Graphics Capture take the pictures, and Media
//! Foundation's H.264 encoder encodes them. The rest of this module is the
//! same for both. WKWebView cannot capture the screen, so on
//! macOS 14 and later Rust does it all: ScreenCaptureKit's system picker
//! chooses the source, an `SCStream` captures it, VideoToolbox encodes H.264
//! in hardware, and every encoded frame goes straight into hub-app's share
//! through the push gate, never through the webview (`macos.rs` holds the
//! platform's side). The share's sound is not the stream's: a picker's
//! display stream gets silence for its sound on macOS 26 without the Screen
//! Recording permission. It is the share's sound capture (`sound.rs`, a Core
//! Audio tap on macOS 14.2 and later), as for a webview capture.
//!
//! ## Going live
//!
//! [`DesktopState::screen_share_start_native`] takes the Go Live modal's
//! choice -- a screen or a window, the quality, the sound -- and shows the
//! system picker for that kind. A picker the person closes is no error
//! (`screen_share_capture_cancelled`), nor is one the webview closes
//! ([`DesktopState::screen_share_cancel_pick_native`], its Stop while the
//! picker is open) or one left open for [`PICK_TIMEOUT`], which would hold
//! every later start. Once a source is picked the capture
//! starts (a missing Screen Recording permission refuses it as
//! `screen_share_capture_denied`), and only then does the share go live, so no
//! viewer sees a badge before there is a picture. The share's events go to the
//! webview on its channel as for a webview capture; the targets and the
//! keyframe requests among them reach the capture too.
//!
//! ## While live
//!
//! - The share's targets: a bitrate or a frame rate changes the running
//!   encoder. Windows retains its capture source across size changes.
//! - A keyframe request encodes the last captured picture again as a
//!   keyframe, so a viewer who joins a still screen gets a picture at once:
//!   ScreenCaptureKit delivers a picture only when the screen changes.
//! - Change source shows the picker again. The new source's capture starts,
//!   then the old one stops; its first frame is a keyframe. A cancelled picker
//!   changes nothing.
//! - A new quality stages a new encoder or capture, and the viewers get
//!   the new stream info. The sound turned on or off starts or stops the
//!   sound capture only.
//!
//! One change runs at a time ([`NativeShare`]); a frame of a capture that is
//! not the current one is turned back.
//!
//! ## Stopping
//!
//! The capture stops whenever its share's slot is emptied: Stop, the call
//! left, a Listen standing, the app lock -- which stops it at once, before
//! hub-app hears of the lock -- and the webview going away. It also stops on
//! its own errors: a closed window, the system's "Stop sharing", or a capture
//! that failed. Then the webview first hears why (`capture_ended`) and the
//! share stops. Nothing captures while the app is locked: a lock closes an open
//! picker, and the start or change that waited on it is refused.

#[cfg(target_os = "macos")]
mod annex_b;
#[cfg(target_os = "macos")]
mod macos;
mod plan;
#[cfg(target_os = "windows")]
mod report;
#[cfg(test)]
mod tests;
#[cfg(target_os = "windows")]
pub(super) mod windows;

use std::{
    any::Any,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_app::{HubApp, ShareQuality, ShareResolution, ShareSettings, StreamSettings, TrackKind};
use hub_core::wire::AudioCodecProfile;
use serde::Deserialize;

use super::dto::{
    CaptureEndDto, NativeEncoderDto, NativeWayDto, ShareQualityInput, SharerEventDto,
};
use super::frame::FrameHeader;
use super::sound::SoundNotice;
use super::{
    DesktopScreenShare, PublishSlot, PushOutcomeDto, ScreenShareErrorKind,
    ScreenShareStartedResponse, SharerSink, forward_sharer_events, lock, map_screen_share_error,
    push_into,
};
use super::{ForwardEnd, SoundCapture};
use crate::state::{AppLockErrorKind, DesktopState, DesktopStateError};
pub(super) use plan::{CaptureConfig, RateTargets};

/// A future a platform hands back, boxed so the platform is a trait object.
pub(super) type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// What the person shares: one of the Go Live modal's cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceDto {
    Monitor,
    Window,
}

/// `screen_share_start_native`'s request: the Go Live modal's choice.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeShareInput {
    surface: SurfaceDto,
    quality: ShareQualityInput,
    sound: bool,
    /// The source picked in the app's own picker (Windows); `None` where the
    /// system's picker chooses (macOS).
    #[serde(default)]
    source: Option<String>,
}

/// `screen_share_change_source_native`'s request.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeChangeInput {
    /// As [`NativeShareInput::source`].
    #[serde(default)]
    source: Option<String>,
}

/// `screen_share_update_native`'s request: a new quality, or the sound turned
/// on or off.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeUpdateInput {
    quality: ShareQualityInput,
    sound: bool,
}

/// Where a shared monitor sits, for the sharer's draw overlay: its size in
/// physical pixels, its top-left corner on the desktop in physical pixels
/// where the platform says (Windows), and its scale where the platform says
/// (macOS, in thousandths).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MonitorBounds {
    pub(crate) position: Option<(i32, i32)>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) scale_milli: Option<u32>,
}

/// A source the system picker returned.
#[derive(Clone)]
pub(super) struct PickedSource {
    pub(super) surface: SurfaceDto,
    /// Local picker labels only. Never put these in stream metadata or logs.
    pub(super) title: String,
    pub(super) number: Option<u32>,
    /// Its size in pixels.
    pub(super) width: u32,
    pub(super) height: u32,
    /// A monitor's place on the desktop; `None` for a window.
    pub(super) monitor: Option<MonitorBounds>,
    /// The platform's own description of it (macOS: the content filter;
    /// Windows: the monitor or the window).
    pub(super) content: Arc<dyn Any + Send + Sync>,
}

/// A local tile sample. The system picker can withhold the source name.
#[derive(serde::Serialize)]
pub struct NativePreviewDto {
    surface: SurfaceDto,
    title: String,
    number: Option<u32>,
    width: u32,
    height: u32,
    // One 256 x 144 studio-range BT.709 image, never an encoded video frame.
    nv12: Option<String>,
}

impl std::fmt::Debug for PickedSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PickedSource")
            .field("surface", &self.surface)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// What the picker came back with.
#[derive(Debug)]
pub(super) enum PickOutcome {
    Picked(PickedSource),
    /// The person closed it, or the app lock did.
    Cancelled,
}

/// Why a picker or a capture did not start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CaptureFailure {
    /// Screen Recording is not allowed for this app.
    #[cfg_attr(
        not(target_os = "macos"),
        allow(dead_code, reason = "only macOS asks for a permission")
    )]
    Denied,
    Failed,
}

impl CaptureFailure {
    const fn error(self) -> DesktopStateError {
        DesktopStateError::ScreenShare(match self {
            Self::Denied => ScreenShareErrorKind::CaptureDenied,
            Self::Failed => ScreenShareErrorKind::CaptureFailed,
        })
    }
}

/// Why a running capture stopped on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CaptureEnd {
    /// The person stopped it from the system's own controls.
    #[cfg_attr(
        not(target_os = "macos"),
        allow(dead_code, reason = "only macOS has the system's own Stop")
    )]
    Stopped,
    /// The shared window closed, or the shared display went away.
    SourceClosed,
    Failed,
}

/// One encoded frame of a capture: H.264, Annex B.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NativeFrame {
    pub(super) keyframe: bool,
    pub(super) timestamp_us: u64,
    /// When its picture was captured, on this device's Unix clock in
    /// microseconds; `0` where the platform gives no such time (the share
    /// stamps it when it signs the frame).
    pub(super) capture_unix_us: u64,
    pub(super) payload: Vec<u8>,
}

/// What became of a frame a capture handed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FrameVerdict {
    Taken,
    /// Turned back: the next frame the encoder makes should be a keyframe.
    KeyframeNext,
}

/// How a native capture took its pictures over a stats window.
#[cfg_attr(
    target_os = "macos",
    allow(dead_code, reason = "only the Windows capture counts its frames")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NativeWay {
    /// A monitor, through Desktop Duplication.
    Monitor,
    /// A window, through its monitor cropped to it, for most of the window.
    Crop,
    /// A window, through its own capture, for most of the window.
    Window,
}

/// What a native capture counted over one stats window (Windows).
#[cfg_attr(
    target_os = "macos",
    allow(dead_code, reason = "only the Windows capture counts its frames")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NativeStats {
    pub(super) window_ms: u32,
    /// New pictures the source delivered.
    pub(super) captured: u32,
    /// Pictures encoded, repeats included.
    pub(super) encoded: u32,
    /// Of those, the last picture again.
    pub(super) repeated: u32,
    /// Frames the share took.
    pub(super) sent: u32,
    pub(super) way: NativeWay,
    /// The GPU's encoder, or the software one.
    pub(super) hardware: bool,
}

/// Where a capture hands what it makes, on the capture's own threads.
pub(super) trait CaptureSink: Send + Sync {
    fn video(&self, frame: NativeFrame) -> FrameVerdict;
    fn ended(&self, end: CaptureEnd);
    #[cfg(target_os = "windows")]
    fn capture_limited(&self) {}
    /// The capture's numbers of the last stats window.
    #[cfg(target_os = "windows")]
    fn stats(&self, _stats: NativeStats) {}
    /// Whether the share's queue is under pressure: the capture drops
    /// pictures before encoding them.
    #[cfg(target_os = "windows")]
    fn pressured(&self) -> bool {
        false
    }
}

/// Commit an encoder prepared on the capture thread. Dropping this
/// without calling it keeps the current stream and its encoder intact.
type PreparedResize = Box<dyn FnOnce(RateTargets) -> Result<(), CaptureFailure> + Send>;
type ResizeFuture = BoxFuture<Result<PreparedResize, CaptureFailure>>;

/// A running capture. Dropping it stops it, without waiting for its threads.
pub(super) trait RunningCapture: Send {
    /// Take the last thumbnail and request another one. Captures without
    /// a CPU-readable preview keep their source card.
    fn take_preview(&self) -> Option<Vec<u8>> {
        None
    }

    /// Exclusive sources can stage a new output pipeline without reopening
    /// the source. Other sources use a new capture and a new serial.
    fn prepare_resize(
        &self,
        _source: &PickedSource,
        _config: CaptureConfig,
    ) -> Option<ResizeFuture> {
        None
    }
    /// Aims the encoder at `rate` from the next frame on.
    fn set_rate(&self, rate: RateTargets);
    /// Encodes the last captured picture again, as a keyframe.
    fn request_keyframe(&self);
}

/// The system's picker and capture (`macos.rs`; a fake in the tests).
pub(super) trait CapturePlatform: Send + Sync {
    /// Shows the picker for `surface`'s kind of source.
    fn pick(&self, surface: SurfaceDto) -> BoxFuture<Result<PickOutcome, CaptureFailure>>;
    /// Closes the platform picker as cancelled.
    fn cancel_pick(&self);
    /// Starts capturing `source` at `config`, handing what it makes to `sink`.
    fn start(
        &self,
        source: &PickedSource,
        config: CaptureConfig,
        sink: Arc<dyn CaptureSink>,
    ) -> BoxFuture<Result<Box<dyn RunningCapture>, CaptureFailure>>;
}

/// Where a native share's frames and news go: the live share (the desktop's
/// [`DesktopLink`]; a fake in the tests).
pub(super) trait ShareLink: Send + Sync {
    fn push_video(&self, frame: NativeFrame) -> FrameVerdict;
    /// What the encoder produces changed: the share and its viewers hear it.
    fn stream_changed(&self, settings: ShareSettings) -> BoxFuture<Result<(), DesktopStateError>>;
    /// The capture stopped on its own: the webview hears why, then the share
    /// stops.
    fn capture_ended(&self, end: CaptureEnd);
    /// The share's sound looks blocked: the webview hears it.
    fn sound_blocked(&self);
    fn capture_limited(&self) {}
    /// The capture's numbers: the webview's Stats show them.
    #[cfg(target_os = "windows")]
    fn stats(&self, _stats: NativeStats) {}
    /// Whether the share's queue is under pressure ([`pressured`]).
    #[cfg(target_os = "windows")]
    fn pressured(&self) -> bool {
        false
    }
}

/// The share's queue room at or below which a capture drops pictures before
/// encoding them: the queue holds 8, so at most 6 encoded frames wait.
#[cfg(any(target_os = "windows", test))]
pub(super) const PUSH_ROOM_LOW: usize = 2;

/// Whether a share queue with `room` left is under pressure; `None` (no
/// call) is not.
#[cfg(any(target_os = "windows", test))]
pub(super) fn pressured(room: Option<usize>) -> bool {
    room.is_some_and(|room| room <= PUSH_ROOM_LOW)
}

/// What a capture is asked for, apart from its source.
#[derive(Clone, Copy, Debug)]
struct Plan {
    quality: ShareQuality,
    /// The size preset the encoder works at: the quality's, or one below.
    resolution: ShareResolution,
    rate: RateTargets,
    sound: bool,
}

/// A capture that started and is not the current one yet; dropping it stops
/// it.
struct Started {
    serial: u64,
    capture: Box<dyn RunningCapture>,
}

enum Replacement {
    Capture(Started),
    Resize(PreparedResize),
}

/// What a native share captures now.
struct NativeState {
    source: PickedSource,
    quality: ShareQuality,
    /// The size preset the encoder works at: the quality's, or one below.
    resolution: ShareResolution,
    requested_resolution: ShareResolution,
    rate: RateTargets,
    sound: bool,
    config: CaptureConfig,
    capture: Option<Box<dyn RunningCapture>>,
}

/// One live native share (see the module doc): its source, its quality, and
/// the capture running now.
pub(super) struct NativeShare {
    platform: Arc<dyn CapturePlatform>,
    picker: Arc<OpenPicker>,
    pick_id: Arc<()>,
    link: Arc<dyn ShareLink>,
    state: Mutex<NativeState>,
    /// The number of the capture whose frames count; frames of any other are
    /// turned back. Read on the capture's threads, which never take `state`.
    current: AtomicU64,
    next_serial: AtomicU64,
    closed: AtomicBool,
    /// One change at a time.
    changes: tokio::sync::Mutex<()>,
}

/// The sink of the capture numbered `serial`.
struct SerialSink {
    share: Weak<NativeShare>,
    serial: u64,
}

impl SerialSink {
    fn current(&self) -> Option<Arc<NativeShare>> {
        self.share
            .upgrade()
            .filter(|share| share.is_current(self.serial))
    }
}

impl CaptureSink for SerialSink {
    #[cfg(target_os = "windows")]
    fn capture_limited(&self) {
        if let Some(share) = self.current() {
            share.link.capture_limited();
        }
    }

    fn video(&self, frame: NativeFrame) -> FrameVerdict {
        match self.current() {
            Some(share) => share.link.push_video(frame),
            None => FrameVerdict::KeyframeNext,
        }
    }

    fn ended(&self, end: CaptureEnd) {
        if let Some(share) = self.current() {
            share.end(end);
        }
    }

    #[cfg(target_os = "windows")]
    fn stats(&self, stats: NativeStats) {
        if let Some(share) = self.current() {
            share.link.stats(stats);
        }
    }

    #[cfg(target_os = "windows")]
    fn pressured(&self) -> bool {
        self.current().is_some_and(|share| share.link.pressured())
    }
}

/// The stream settings a capture at `config` produces, at `quality`, with
/// or without the sound. A native capture is always the screen track.
fn settings_of(quality: ShareQuality, config: &CaptureConfig, sound: bool) -> ShareSettings {
    ShareSettings {
        quality,
        stream: StreamSettings {
            codec: AudioCodecProfile::H264_ANNEXB,
            width: config.width,
            height: config.height,
            fps: config.capture_fps,
            audio: sound,
            source: hub_app::TrackKind::SCREEN,
            low: false,
        },
    }
}

/// What a quality aims for before the share says otherwise.
const fn rate_of(quality: ShareQuality) -> RateTargets {
    RateTargets {
        bitrate_bps: quality.target_bps(),
        fps: quality.frame_rate.fps(),
    }
}

fn config_of(
    source: &PickedSource,
    quality: ShareQuality,
    resolution: ShareResolution,
    rate: RateTargets,
) -> Result<CaptureConfig, DesktopStateError> {
    CaptureConfig::of((source.width, source.height), quality, resolution, rate).ok_or(
        DesktopStateError::ScreenShare(ScreenShareErrorKind::InvalidSettings),
    )
}

/// How long the system's picker may stay open: one that never answers is
/// closed as cancelled.
const PICK_TIMEOUT: Duration = Duration::from_secs(120);

// The system has one picker. Registering it and cancelling its owner share one lock.
type OpenPicker = Mutex<Option<Arc<()>>>;

/// The picker's answer for `surface`, cancelled once [`PICK_TIMEOUT`] passed.
async fn pick_within(
    platform: &Arc<dyn CapturePlatform>,
    surface: SurfaceDto,
    picker: &OpenPicker,
    share: Option<&NativeShare>,
) -> Result<PickOutcome, DesktopStateError> {
    let id = share.map_or_else(|| Arc::new(()), |owner| Arc::clone(&owner.pick_id));
    let pending = {
        let mut current = lock(picker);
        if share.is_some_and(|owner| owner.is_closed()) {
            return Ok(PickOutcome::Cancelled);
        }
        *current = Some(Arc::clone(&id));
        platform.pick(surface)
    };
    let answer = tokio::time::timeout(PICK_TIMEOUT, pending).await;
    let mut current = lock(picker);
    if !current.as_ref().is_some_and(|open| Arc::ptr_eq(open, &id)) {
        return Ok(PickOutcome::Cancelled);
    }
    *current = None;
    match answer {
        Ok(answer) => answer.map_err(CaptureFailure::error),
        Err(_) => {
            platform.cancel_pick();
            Ok(PickOutcome::Cancelled)
        }
    }
}

/// Stops a share's sound capture off the async runtime's threads, and
/// never under the share's lock: its drop joins the capture's thread, which
/// takes a moment, while the pictures keep going through that lock.
fn stop_sound(sound: Option<SoundCapture>) {
    if let Some(sound) = sound {
        tokio::task::spawn_blocking(move || drop(sound));
    }
}

/// Tells `link` when the share's sound looks blocked.
fn sound_notice(link: Arc<dyn ShareLink>) -> SoundNotice {
    Arc::new(move || link.sound_blocked())
}

/// The app's own picker's choice `id` of `surface`'s kind: a source it
/// listed and that can still be shared, else `screen_share_capture_failed`.
/// Only Windows has its own picker.
fn chosen(surface: SurfaceDto, id: &str) -> Result<PickOutcome, DesktopStateError> {
    #[cfg(target_os = "windows")]
    let picked = windows::chosen_source(surface, id);
    #[cfg(not(target_os = "windows"))]
    let picked: Option<PickedSource> = {
        let _ = (surface, id);
        None
    };
    picked
        .map(PickOutcome::Picked)
        .ok_or_else(|| CaptureFailure::Failed.error())
}

const fn not_live() -> DesktopStateError {
    DesktopStateError::ScreenShare(ScreenShareErrorKind::NotLive)
}

const fn cancelled() -> DesktopStateError {
    DesktopStateError::ScreenShare(ScreenShareErrorKind::CaptureCancelled)
}

impl NativeShare {
    /// Starts capturing `source` at `quality`; the share it feeds goes live
    /// after this returns.
    pub(super) async fn start(
        platform: Arc<dyn CapturePlatform>,
        picker: Arc<OpenPicker>,
        link: Arc<dyn ShareLink>,
        source: PickedSource,
        quality: ShareQuality,
        sound: bool,
    ) -> Result<Arc<Self>, DesktopStateError> {
        let rate = rate_of(quality);
        let config = config_of(&source, quality, quality.resolution, rate)?;
        let share = Arc::new(Self {
            platform,
            picker,
            pick_id: Arc::new(()),
            link,
            state: Mutex::new(NativeState {
                source,
                quality,
                resolution: quality.resolution,
                requested_resolution: quality.resolution,
                rate,
                sound,
                config,
                capture: None,
            }),
            current: AtomicU64::new(0),
            next_serial: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            changes: tokio::sync::Mutex::new(()),
        });
        let source = lock(&share.state).source.clone();
        share.run(&source, config).await?;
        Ok(share)
    }

    fn preview(&self) -> Result<NativePreviewDto, DesktopStateError> {
        let (source, pixels) = {
            let state = lock(&self.state);
            let capture = state.capture.as_ref().ok_or_else(not_live)?;
            (state.source.clone(), capture.take_preview())
        };
        if self.is_closed() {
            return Err(not_live());
        }
        Ok(NativePreviewDto {
            surface: source.surface,
            title: source.title,
            number: source.number,
            width: source.width,
            height: source.height,
            nv12: pixels.map(|bytes| data_encoding::BASE64.encode(&bytes)),
        })
    }

    /// The shared monitor's place on the desktop; `None` for a window.
    fn monitor(&self) -> Option<MonitorBounds> {
        lock(&self.state).source.monitor
    }

    /// The settings the share goes live with, and is at now.
    pub(super) fn settings(&self) -> ShareSettings {
        let state = lock(&self.state);
        settings_of(state.quality, &state.config, state.sound)
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn is_current(&self, serial: u64) -> bool {
        !self.closed.load(Ordering::Acquire) && self.current.load(Ordering::Acquire) == serial
    }

    /// Starts a capture of `source` at `config` and makes it the current one;
    /// the one it replaces stops after it started. Refused once closed.
    async fn run(
        self: &Arc<Self>,
        source: &PickedSource,
        config: CaptureConfig,
    ) -> Result<(), DesktopStateError> {
        let started = self.launch(source, config).await?;
        self.commit(Replacement::Capture(started), source, config, None)
    }

    /// Starts a capture of `source` at `config`, which is not the current one
    /// until committed: its frames are turned back meanwhile. Refused once
    /// closed.
    async fn launch(
        self: &Arc<Self>,
        source: &PickedSource,
        config: CaptureConfig,
    ) -> Result<Started, DesktopStateError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(not_live());
        }
        let serial = self.next_serial.fetch_add(1, Ordering::AcqRel);
        let sink: Arc<dyn CaptureSink> = Arc::new(SerialSink {
            share: Arc::downgrade(self),
            serial,
        });
        let capture = self
            .platform
            .start(source, config, sink)
            .await
            .map_err(CaptureFailure::error)?;
        Ok(Started { serial, capture })
    }

    /// Publish a new capture or commit a staged resize only after the
    /// share accepts the settings. No frame from a new size goes out early.
    fn commit(
        &self,
        replacement: Replacement,
        source: &PickedSource,
        mut config: CaptureConfig,
        plan: Option<Plan>,
    ) -> Result<(), DesktopStateError> {
        let replaced = {
            let mut state = lock(&self.state);
            if self.closed.load(Ordering::Acquire) {
                return Err(not_live());
            }
            let staged_rate = config.rate;
            if plan.is_some_and(|plan| plan.quality == state.quality) {
                // A newer rate may have arrived during encoder setup.
                config.rate = state.rate;
            }
            let replaced = match replacement {
                Replacement::Capture(started) => {
                    if staged_rate != config.rate {
                        started.capture.set_rate(config.rate);
                    }
                    self.current.store(started.serial, Ordering::Release);
                    state.capture.replace(started.capture)
                }
                Replacement::Resize(apply) => {
                    apply(config.rate).map_err(CaptureFailure::error)?;
                    None
                }
            };
            state.source = source.clone();
            state.config = config;
            if let Some(plan) = plan {
                if state.quality != plan.quality {
                    state.requested_resolution = plan.resolution;
                }
                state.quality = plan.quality;
                state.resolution = plan.resolution;
                state.rate = config.rate;
                state.sound = plan.sound;
            }
            replaced
        };
        drop(replaced);
        Ok(())
    }

    /// Prepares the output with `change` applied to what it captures now
    /// -- and on `source`, if given. The share hears of a new stream before
    /// the new capture counts: refused, the new capture stops and the one
    /// running now goes on, as it does if the new one does not start.
    async fn restart(
        self: &Arc<Self>,
        change: impl FnOnce(&mut Plan),
        source: Option<PickedSource>,
    ) -> Result<(), DesktopStateError> {
        let (source, plan, before) = {
            let state = lock(&self.state);
            let mut plan = Plan {
                quality: state.quality,
                resolution: state.resolution,
                rate: state.rate,
                sound: state.sound,
            };
            change(&mut plan);
            let source = source.unwrap_or_else(|| state.source.clone());
            (
                source,
                plan,
                settings_of(state.quality, &state.config, state.sound),
            )
        };
        let config = config_of(&source, plan.quality, plan.resolution, plan.rate)?;
        let resize = lock(&self.state)
            .capture
            .as_ref()
            .and_then(|capture| capture.prepare_resize(&source, config));
        let replacement = match resize {
            Some(prepare) => Replacement::Resize(prepare.await.map_err(CaptureFailure::error)?),
            None => Replacement::Capture(self.launch(&source, config).await?),
        };
        let after = settings_of(plan.quality, &config, plan.sound);
        if after != before {
            self.link.stream_changed(after).await?;
        }
        self.commit(replacement, &source, config, Some(plan))
    }

    /// Shares `chosen`, the app's own picker's choice, or else shows the
    /// system's picker again and shares what is picked; a cancelled picker
    /// changes nothing.
    pub(super) async fn change_source(
        self: &Arc<Self>,
        chosen: Option<PickedSource>,
    ) -> Result<(), DesktopStateError> {
        let _turn = self.changes.lock().await;
        if let Some(source) = chosen {
            return self.restart(|_| {}, Some(source)).await;
        }
        let surface = lock(&self.state).source.surface;
        match pick_within(&self.platform, surface, &self.picker, Some(self)).await? {
            PickOutcome::Cancelled => Err(cancelled()),
            PickOutcome::Picked(source) => self.restart(|_| {}, Some(source)).await,
        }
    }

    /// Captures at `quality`, with or without the sound, from now on: a new
    /// quality starts the capture over, the sound alone only tells the share.
    pub(super) async fn update(
        self: &Arc<Self>,
        quality: ShareQuality,
        sound: bool,
    ) -> Result<(), DesktopStateError> {
        let _turn = self.changes.lock().await;
        if self.is_closed() {
            return Err(not_live());
        }
        let sound_only = {
            let state = lock(&self.state);
            (state.quality == quality).then(|| {
                (
                    settings_of(state.quality, &state.config, state.sound),
                    settings_of(state.quality, &state.config, sound),
                )
            })
        };
        if let Some((before, after)) = sound_only {
            // The share hears of it first; refused, nothing changed.
            if after != before {
                self.link.stream_changed(after).await?;
            }
            lock(&self.state).sound = sound;
            return Ok(());
        }
        self.restart(
            |plan| {
                if plan.quality != quality {
                    plan.quality = quality;
                    plan.resolution = quality.resolution;
                    plan.rate = rate_of(quality);
                }
                plan.sound = sound;
            },
            None,
        )
        .await
    }

    /// Takes in what the share tells its sharer: the targets and the
    /// keyframe requests reach the capture.
    pub(super) fn observe(self: &Arc<Self>, event: &SharerEventDto) {
        match event {
            SharerEventDto::KeyframeWanted { .. } => {
                if let Some(capture) = lock(&self.state).capture.as_ref() {
                    capture.request_keyframe();
                }
            }
            SharerEventDto::Targets {
                bitrate_bps,
                fps,
                resolution,
                ..
            } => self.target(
                RateTargets {
                    bitrate_bps: *bitrate_bps,
                    fps: *fps,
                },
                ShareResolution::from(*resolution),
            ),
            _ => {}
        }
    }

    /// Apply the live rate immediately and serialize size changes.
    fn target(self: &Arc<Self>, rate: RateTargets, resolution: ShareResolution) {
        let resize = {
            let mut state = lock(&self.state);
            let rate = RateTargets {
                bitrate_bps: rate.bitrate_bps,
                fps: rate.fps.clamp(1, state.config.capture_fps),
            };
            state.rate = rate;
            state.config.rate = rate;
            if let Some(capture) = state.capture.as_ref() {
                capture.set_rate(rate);
            }
            let previous = std::mem::replace(&mut state.requested_resolution, resolution);
            previous != resolution || state.resolution != resolution
        };
        if resize && let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let share = Arc::clone(self);
            runtime.spawn(async move {
                let _turn = share.changes.lock().await;
                // Targets that came while another change ran may find the
                // capture at that size already.
                {
                    let state = lock(&share.state);
                    if state.resolution == resolution || state.requested_resolution != resolution {
                        return;
                    }
                }
                let resized = share
                    .restart(|plan| plan.resolution = resolution, None)
                    .await;
                if let Err(error) = resized
                    && !share.is_closed()
                {
                    share.link.capture_limited();
                    tracing::warn!(
                        ?error,
                        ?resolution,
                        "screen share: capture resize failed, previous size retained"
                    );
                }
            });
        }
    }

    /// The capture stopped on its own: the share closes, and the webview and
    /// the share hear why.
    fn end(&self, end: CaptureEnd) {
        if self.close() {
            self.link.capture_ended(end);
        }
    }

    /// Stops the capture for good. Whether this call closed it.
    pub(super) fn close(&self) -> bool {
        if self.closed.swap(true, Ordering::AcqRel) {
            return false;
        }
        {
            let mut current = lock(&self.picker);
            if current
                .as_ref()
                .is_some_and(|open| Arc::ptr_eq(open, &self.pick_id))
            {
                *current = None;
                self.platform.cancel_pick();
            }
        }
        let capture = lock(&self.state).capture.take();
        drop(capture);
        true
    }
}

impl Drop for NativeShare {
    fn drop(&mut self) {
        self.close();
    }
}

/// A native share as its share's slot holds it: emptying the slot, whichever
/// way, stops the capture.
pub(super) struct NativeSlot {
    id: u64,
    share: Arc<NativeShare>,
}

impl Drop for NativeSlot {
    fn drop(&mut self) {
        self.share.close();
        // The share is over: its picker's listing goes with it.
        #[cfg(target_os = "windows")]
        windows::forget_sources();
    }
}

impl std::fmt::Debug for NativeSlot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativeSlot")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// The live share a native capture feeds, through its slot's push gate.
struct DesktopLink {
    /// The number of the native share; its slot carries the same.
    id: u64,
    screen: Weak<DesktopScreenShare>,
    app: Arc<HubApp>,
    /// The share's frame count: one capture after another, it only grows.
    sequence: AtomicU64,
    sink: SharerSink,
    runtime: tokio::runtime::Handle,
}

impl DesktopLink {
    /// Runs `with` on the publications of this device, if the live native
    /// share is still the screen's slot.
    fn with_slot<T>(
        &self,
        with: impl FnOnce(&mut std::collections::BTreeMap<TrackKind, PublishSlot>) -> T,
    ) -> Option<T> {
        let screen = self.screen.upgrade()?;
        let mut publish = lock(&screen.publish);
        let live = publish.get(&TrackKind::SCREEN).is_some_and(|slot| {
            slot.native
                .as_ref()
                .is_some_and(|native| native.id == self.id)
        });
        live.then(|| with(&mut publish))
    }
}

impl ShareLink for DesktopLink {
    fn capture_limited(&self) {
        if self.with_slot(|_| ()).is_some() {
            let _ = (self.sink)(SharerEventDto::Notice {
                notice: super::dto::SharerNoticeDto::CaptureLimited,
            });
        }
    }

    fn push_video(&self, frame: NativeFrame) -> FrameVerdict {
        let pushed = self.with_slot(|publish| {
            let generation = publish
                .get(&TrackKind::SCREEN)
                .map(PublishSlot::generation)
                .unwrap_or(0);
            let header = FrameHeader {
                keyframe: frame.keyframe,
                codec: AudioCodecProfile::H264_ANNEXB,
                track: TrackKind::SCREEN,
                encoding: 0,
                temporal: 0,
                generation,
                sequence: self.sequence.fetch_add(1, Ordering::AcqRel) + 1,
                timestamp_us: frame.timestamp_us,
                capture_unix_us: frame.capture_unix_us,
            };
            push_into(publish, &self.app, &header, frame.payload)
        });
        match pushed {
            Some(Ok(PushOutcomeDto::Accepted)) => FrameVerdict::Taken,
            _ => FrameVerdict::KeyframeNext,
        }
    }

    fn stream_changed(&self, settings: ShareSettings) -> BoxFuture<Result<(), DesktopStateError>> {
        let generation = self
            .with_slot(|publish| publish.get(&TrackKind::SCREEN).map(PublishSlot::generation))
            .flatten();
        let app = Arc::clone(&self.app);
        Box::pin(async move {
            let generation = generation.ok_or_else(not_live)?;
            app.screen_share()
                .update_share(TrackKind::SCREEN, generation, settings)
                .await
                .map_err(map_screen_share_error)
        })
    }

    fn sound_blocked(&self) {
        if self.with_slot(|_| ()).is_some() {
            let _ = (self.sink)(SharerEventDto::SoundBlocked);
        }
    }

    #[cfg(target_os = "windows")]
    fn stats(&self, stats: NativeStats) {
        if self.with_slot(|_| ()).is_some() {
            let _ = (self.sink)(SharerEventDto::native_stats(stats));
        }
    }

    #[cfg(target_os = "windows")]
    fn pressured(&self) -> bool {
        pressured(self.app.screen_share().push_room())
    }

    fn capture_ended(&self, end: CaptureEnd) {
        if self.with_slot(|_| ()).is_none() {
            return;
        }
        let _ = (self.sink)(SharerEventDto::CaptureEnded {
            reason: CaptureEndDto::of(end),
        });
        let app = Arc::clone(&self.app);
        self.runtime.spawn(async move {
            let _ = app.screen_share().stop(TrackKind::SCREEN).await;
        });
    }
}

/// This app's native capture: the platform, where the system has one.
pub(super) struct NativeCapturer {
    platform: Arc<dyn CapturePlatform>,
    picker: Arc<OpenPicker>,
    next_id: AtomicU64,
}

impl NativeCapturer {
    pub(super) fn new(platform: Arc<dyn CapturePlatform>) -> Self {
        Self {
            platform,
            picker: Arc::default(),
            next_id: AtomicU64::new(1),
        }
    }

    /// macOS 14 and later, whose system picker it uses; Windows 10 1903 and
    /// later, unless the person turned it off. None in this crate's unit
    /// tests, which hand in a fake where they need one.
    pub(super) fn system() -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        #[cfg(target_os = "macos")]
        return macos::platform().map(Self::new);
        #[cfg(target_os = "windows")]
        return windows::platform().map(Self::new);
    }

    pub(super) fn cancel_pick(&self) {
        let mut current = lock(&self.picker);
        *current = None;
        self.platform.cancel_pick();
    }
}

impl DesktopScreenShare {
    /// The app locks: an open picker closes as cancelled, and the native
    /// capture stops at once, before hub-app hears of the lock.
    pub(super) fn stop_native_capture(&self) {
        if let Some(capturer) = self.native.get() {
            capturer.cancel_pick();
        }
        // Nothing listed before the lock can be shared after it.
        #[cfg(target_os = "windows")]
        windows::forget_sources();
        let native = lock(&self.publish)
            .get_mut(&TrackKind::SCREEN)
            .and_then(|slot| slot.native.take());
        drop(native);
    }

    fn native_capturer(&self) -> Result<&NativeCapturer, DesktopStateError> {
        self.native.get().ok_or(DesktopStateError::ScreenShare(
            ScreenShareErrorKind::CaptureUnavailable,
        ))
    }

    /// The native share of the live share, if it is one.
    fn native_share(&self) -> Result<Arc<NativeShare>, DesktopStateError> {
        lock(&self.publish)
            .get(&TrackKind::SCREEN)
            .ok_or_else(not_live)?
            .native
            .as_ref()
            .map(|native| Arc::clone(&native.share))
            .ok_or_else(not_live)
    }
}

impl DesktopState {
    /// Only the active local native publication may supply a preview.
    pub(crate) fn screen_share_native_preview(
        &self,
        generation: &str,
    ) -> Result<NativePreviewDto, DesktopStateError> {
        self.require_app_unlocked()?;
        let share = {
            let publish = lock(&self.screen_share.publish);
            let slot = publish
                .get(&TrackKind::SCREEN)
                .filter(|slot| slot.generation().to_string() == generation)
                .ok_or_else(not_live)?;
            Arc::clone(&slot.native.as_ref().ok_or_else(not_live)?.share)
        };
        share.preview()
    }

    /// Goes live with a native capture (see the module doc), telling `sink`
    /// what the share tells its sharer. Refused while the app is locked,
    /// while this device is live, and where there is no native capture.
    pub(crate) async fn screen_share_start_native(
        &self,
        request: NativeShareInput,
        sink: SharerSink,
    ) -> Result<ScreenShareStartedResponse, DesktopStateError> {
        self.require_app_unlocked()?;
        let capturer = self.screen_share.native_capturer()?;
        if !self.screen_share.native_capture() {
            return Err(DesktopStateError::ScreenShare(
                ScreenShareErrorKind::CaptureUnavailable,
            ));
        }
        let quality = request.quality.into_hub()?;
        if lock(&self.screen_share.publish).contains_key(&TrackKind::SCREEN) {
            return Err(DesktopStateError::ScreenShare(
                ScreenShareErrorKind::AlreadyLive,
            ));
        }
        let picked = match request.source.as_deref() {
            Some(id) => chosen(request.surface, id)?,
            None => {
                pick_within(&capturer.platform, request.surface, &capturer.picker, None).await?
            }
        };
        // The app locked while the picker was open, which closed it.
        self.require_app_unlocked()?;
        let PickOutcome::Picked(source) = picked else {
            return Err(cancelled());
        };
        let id = capturer.next_id.fetch_add(1, Ordering::AcqRel);
        let link = Arc::new(DesktopLink {
            id,
            screen: Arc::downgrade(&self.screen_share),
            app: Arc::clone(&self.app),
            sequence: AtomicU64::new(0),
            sink: Arc::clone(&sink),
            runtime: tokio::runtime::Handle::current(),
        });
        let notices: Arc<dyn ShareLink> = Arc::clone(&link) as Arc<dyn ShareLink>;
        let share = NativeShare::start(
            Arc::clone(&capturer.platform),
            Arc::clone(&capturer.picker),
            link,
            source,
            quality,
            request.sound,
        )
        .await?;
        // The app locked while the capture started: nothing captures behind
        // the lock.
        if let Err(error) = self.require_app_unlocked() {
            share.close();
            return Err(error);
        }
        // The sound's capture runs before the share goes live, as a webview
        // capture's does, and stops if it does not.
        let sound = if request.sound {
            let blocked = sound_notice(notices);
            match SoundCapture::start_with_notice(&self.screen_share.sound, &self.app, blocked)
                .await
            {
                Ok(sound) => Some(sound),
                Err(error) => {
                    share.close();
                    return Err(error);
                }
            }
        } else {
            None
        };
        // The app locked while the sound's capture started.
        if let Err(error) = self.require_app_unlocked() {
            stop_sound(sound);
            share.close();
            return Err(error);
        }
        let session = match self.app.screen_share().start(share.settings()).await {
            Ok(session) => session,
            Err(error) => {
                share.close();
                return Err(map_screen_share_error(error));
            }
        };
        let generation = session.generation;
        let mut slot = PublishSlot::new(generation);
        slot.sound = sound;
        slot.native = Some(NativeSlot {
            id,
            share: Arc::clone(&share),
        });
        lock(&self.screen_share.publish).insert(TrackKind::SCREEN, slot);
        let observed = Arc::downgrade(&share);
        let events: SharerSink = Arc::new(move |event| {
            if let Some(share) = observed.upgrade() {
                share.observe(&event);
            }
            sink(event)
        });
        let screen = Arc::clone(&self.screen_share);
        let app = Arc::clone(&self.app);
        tokio::spawn(async move {
            let end = forward_sharer_events(session.events, &events).await;
            // Nothing shows a share whose webview is gone.
            if screen.finish_publication(TrackKind::SCREEN, generation)
                && end == ForwardEnd::SinkClosed
            {
                let _ = app.screen_share().stop(TrackKind::SCREEN).await;
            }
        });
        // The app locked between the check and the start: the share ends.
        if self.app_locked() == Some(true) {
            self.screen_share_lock_stop().await;
            return Err(DesktopStateError::AppLock(AppLockErrorKind::Locked));
        }
        // The capture stopped on its own before the share was live, so
        // nobody heard of it: the share ends.
        if share.is_closed() {
            let _ = self.app.screen_share().stop(TrackKind::SCREEN).await;
            return Err(CaptureFailure::Failed.error());
        }
        Ok(ScreenShareStartedResponse::of(generation))
    }

    /// Closes an open picker as cancelled: the webview's Stop while a start
    /// or a change of source waits on it.
    /// The monitor the live native screen share captures, for the draw
    /// overlay; `None` without one, or for a shared window.
    pub(crate) fn screen_share_native_monitor(&self) -> Option<MonitorBounds> {
        lock(&self.screen_share.publish)
            .get(&TrackKind::SCREEN)
            .and_then(|slot| slot.native.as_ref())
            .and_then(|native| native.share.monitor())
    }

    pub fn screen_share_cancel_pick_native(&self) {
        if let Some(capturer) = self.screen_share.native.get() {
            capturer.cancel_pick();
        }
    }

    /// Shows the picker again and shares what is picked (see the module
    /// doc). Refused while the app is locked or no native share is live; a
    /// cancelled picker is `screen_share_capture_cancelled` and changes
    /// nothing.
    pub(crate) async fn screen_share_change_source_native(
        &self,
        request: NativeChangeInput,
    ) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        let share = self.screen_share.native_share()?;
        let chosen = match request.source.as_deref() {
            Some(id) => {
                let surface = lock(&share.state).source.surface;
                match chosen(surface, id)? {
                    PickOutcome::Picked(source) => Some(source),
                    PickOutcome::Cancelled => return Err(cancelled()),
                }
            }
            None => None,
        };
        let changed = share.change_source(chosen).await;
        // The app locked while the picker was open: the lock stopped it all.
        self.require_app_unlocked()?;
        changed
    }

    /// Captures the live native share at a new quality, or with or without
    /// its sound, from now on: a sound capture starts first, or the running
    /// one stops first. Refused with sound where it cannot be captured.
    pub(crate) async fn screen_share_update_native(
        &self,
        request: NativeUpdateInput,
    ) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        let quality = request.quality.into_hub()?;
        let share = self.screen_share.native_share()?;
        let has_sound = lock(&self.screen_share.publish)
            .get(&TrackKind::SCREEN)
            .is_some_and(|slot| slot.sound.is_some());
        let started = if request.sound && !has_sound {
            let blocked = sound_notice(Arc::clone(&share.link));
            Some(
                SoundCapture::start_with_notice(&self.screen_share.sound, &self.app, blocked)
                    .await?,
            )
        } else {
            if !request.sound {
                let sound = lock(&self.screen_share.publish)
                    .get_mut(&TrackKind::SCREEN)
                    .and_then(|slot| slot.sound.take());
                stop_sound(sound);
            }
            None
        };
        share.update(quality, request.sound).await?;
        // The capture joins its share only while that share is still held.
        if let Some(capture) = started
            && let Some(slot) = lock(&self.screen_share.publish)
                .get_mut(&TrackKind::SCREEN)
                .filter(|slot| {
                    slot.native
                        .as_ref()
                        .is_some_and(|native| Arc::ptr_eq(&native.share, &share))
                })
        {
            slot.sound = Some(capture);
        }
        Ok(())
    }
}

/// `screen_share_native_sources`'s request: which kind of source to list.
#[cfg(target_os = "windows")]
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeSourcesInput {
    surface: SurfaceDto,
}

#[cfg(target_os = "windows")]
impl DesktopState {
    /// The monitors or windows the app's own picker offers now, with
    /// thumbnails. Refused while the app is locked (titles and pictures of
    /// other apps) and where there is no native capture.
    pub(crate) async fn screen_share_native_sources(
        &self,
        request: NativeSourcesInput,
    ) -> Result<Vec<windows::NativeSourceDto>, DesktopStateError> {
        self.require_app_unlocked()?;
        self.screen_share.native_capturer()?;
        let surface = request.surface;
        let sources = tokio::task::spawn_blocking(move || windows::list_sources(surface))
            .await
            .map_err(|_| CaptureFailure::Failed.error())?;
        // The app locked while the list was drawn: nothing of it shows.
        if let Err(error) = self.require_app_unlocked() {
            windows::forget_sources();
            return Err(error);
        }
        Ok(sources)
    }
}

impl DesktopStateError {
    /// The native capture's own failure: System Settings did not open.
    #[cfg(target_os = "macos")]
    pub(crate) const fn screen_share_capture_failed() -> Self {
        Self::ScreenShare(ScreenShareErrorKind::CaptureFailed)
    }
}

impl SharerEventDto {
    /// The Stats event of a native capture's numbers.
    #[cfg_attr(
        target_os = "macos",
        allow(dead_code, reason = "only the Windows capture counts its frames")
    )]
    fn native_stats(stats: NativeStats) -> Self {
        Self::NativeStats {
            window_ms: stats.window_ms,
            captured: stats.captured,
            encoded: stats.encoded,
            repeated: stats.repeated,
            sent: stats.sent,
            way: match stats.way {
                NativeWay::Monitor => NativeWayDto::Monitor,
                NativeWay::Crop => NativeWayDto::Crop,
                NativeWay::Window => NativeWayDto::Window,
            },
            encoder: if stats.hardware {
                NativeEncoderDto::Hardware
            } else {
                NativeEncoderDto::Software
            },
        }
    }
}

impl CaptureEndDto {
    const fn of(end: CaptureEnd) -> Self {
        match end {
            CaptureEnd::Stopped => Self::Stopped,
            CaptureEnd::SourceClosed => Self::SourceClosed,
            CaptureEnd::Failed => Self::Failed,
        }
    }
}
