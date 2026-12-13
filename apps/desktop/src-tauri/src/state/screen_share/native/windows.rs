//! The native capture's platform on Windows (see the parent module; owner
//! 2026-11-21, after a windowed game shared through the webview stuttered).
//!
//! ## The picker
//!
//! The app's own picker lists the monitors and windows ([`list_sources`],
//! `sources.rs`) with small thumbnails, and the person's click in it is the
//! consent for that source. Only a source of the latest listing can be
//! shared ([`chosen_source`]): the page cannot name any other window.
//!
//! ## The capture
//!
//! One thread per capture (`capture.rs`) steps at the share's frame rate:
//! a monitor through Desktop Duplication; a window through its monitor
//! cropped to its client area while nothing covers it, else through Windows
//! Graphics Capture (`select.rs`). The GPU crops, scales and converts each
//! picture to NV12 (`gpu.rs`), and the encoder makes H.264 of it.

use hub_core::sync::LockExt;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use data_encoding::BASE64;
use serde::Serialize;

use windows::Graphics::Capture::GraphicsCaptureSession;

use super::{
    BoxFuture, CaptureConfig, CaptureFailure, CapturePlatform, CaptureSink, PickOutcome,
    PickedSource, RunningCapture, SurfaceDto,
};
use capture::Target;
use select::Monitor;

pub(super) mod capture;
mod encoder;
mod gpu;
#[cfg(test)]
mod measure;
mod pointer;
mod pump;
pub(super) mod select;
mod sources;

/// The native capture on Windows: Windows 10 1903 and later, where Windows
/// Graphics Capture is.
pub(super) fn platform() -> Option<Arc<dyn CapturePlatform>> {
    GraphicsCaptureSession::IsSupported()
        .unwrap_or(false)
        .then(|| Arc::new(WinPlatform) as Arc<dyn CapturePlatform>)
}

/// The capture platform of Windows. It has no system picker: the app's own
/// picker's choice comes with the start ([`chosen_source`]).
struct WinPlatform;

impl CapturePlatform for WinPlatform {
    fn pick(&self, _surface: SurfaceDto) -> BoxFuture<Result<PickOutcome, CaptureFailure>> {
        Box::pin(async { Ok(PickOutcome::Cancelled) })
    }

    fn cancel_pick(&self) {}

    fn start(
        &self,
        source: &PickedSource,
        config: CaptureConfig,
        sink: Arc<dyn CaptureSink>,
    ) -> BoxFuture<Result<Box<dyn RunningCapture>, CaptureFailure>> {
        let target = target_of(source);
        if matches!(target, Some(Target::Window(_))) {
            // Asked off the capture's thread; a later window capture of this
            // share goes without the border once Windows said it may.
            gpu::ask_borderless();
        }
        Box::pin(async move {
            let target = target.ok_or(CaptureFailure::Failed)?;
            let factory: capture::EncoderFactory = Box::new(|gpu, config| {
                Ok(Box::new(encoder::MfEncoder::new(config, gpu)?) as Box<dyn capture::Encode>)
            });
            tokio::task::spawn_blocking(move || capture::start(target, config, sink, factory))
                .await
                .map_err(|_| CaptureFailure::Failed)?
                .map(|capture| Box::new(capture) as Box<dyn RunningCapture>)
        })
    }
}

/// How long a thumbnail is reused.
const THUMBNAIL_FOR: Duration = Duration::from_secs(3);

/// One source of the picker, as the page shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSourceDto {
    /// What the page hands back to share it.
    pub id: String,
    pub surface: NativeSourceSurfaceDto,
    /// A window's title; empty for a monitor.
    pub title: String,
    /// A monitor's number, from 1, primary first; `None` for a window.
    pub number: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub minimized: bool,
    /// A PNG data URL; `None` when it could not be drawn.
    pub thumbnail: Option<String>,
}

/// The kind of a picker source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeSourceSurfaceDto {
    Monitor,
    Window,
}

/// A listed source, and who a listed window was when it was listed.
type Listed = HashMap<String, (Target, Option<sources::WindowIdentity>, String)>;

/// The sources of the latest listing, by id.
fn listed() -> &'static Mutex<Listed> {
    static LISTED: std::sync::OnceLock<Mutex<Listed>> = std::sync::OnceLock::new();
    LISTED.get_or_init(Mutex::default)
}

/// Forgets the latest listing: the app locked, or a share ended. A source
/// is only shared from a listing made after.
pub(crate) fn forget_sources() {
    listed().lock_unpoisoned().clear();
    thumbnails().lock_unpoisoned().clear();
}

/// A thumbnail data URL (`None`: could not be drawn), with when it was drawn.
type Thumbnails = HashMap<String, (Instant, Option<String>)>;

/// Thumbnails by id.
fn thumbnails() -> &'static Mutex<Thumbnails> {
    static THUMBNAILS: std::sync::OnceLock<Mutex<Thumbnails>> = std::sync::OnceLock::new();
    THUMBNAILS.get_or_init(Mutex::default)
}

fn monitor_id(monitor: Monitor) -> String {
    format!("m:{}:{}", monitor.adapter, monitor.output)
}

fn window_id(window: isize) -> String {
    format!("w:{window}")
}

/// `id`'s thumbnail, drawn by `draw` unless one of the last
/// [`THUMBNAIL_FOR`] is kept.
fn thumbnail(id: &str, draw: impl FnOnce() -> Option<Vec<u8>>) -> Option<String> {
    if let Some((at, kept)) = thumbnails().lock_unpoisoned().get(id)
        && at.elapsed() < THUMBNAIL_FOR
    {
        return kept.clone();
    }
    let drawn = draw().map(|png| format!("data:image/png;base64,{}", BASE64.encode(&png)));
    thumbnails()
        .lock_unpoisoned()
        .insert(id.to_owned(), (Instant::now(), drawn.clone()));
    drawn
}

/// The monitors or the windows the picker offers now (see the module doc).
/// Blocking: draws thumbnails.
pub(crate) fn list_sources(surface: SurfaceDto) -> Vec<NativeSourceDto> {
    let mut found = HashMap::new();
    let list: Vec<NativeSourceDto> = match surface {
        SurfaceDto::Monitor => sources::monitors()
            .into_iter()
            .map(|each| {
                let id = monitor_id(each.monitor);
                found.insert(
                    id.clone(),
                    (Target::Monitor(each.monitor), None, String::new()),
                );
                let desktop = each.monitor.desktop;
                NativeSourceDto {
                    thumbnail: thumbnail(&id, || sources::monitor_thumbnail(desktop)),
                    id,
                    surface: NativeSourceSurfaceDto::Monitor,
                    title: String::new(),
                    number: Some(each.number),
                    width: desktop.width().unsigned_abs(),
                    height: desktop.height().unsigned_abs(),
                    minimized: false,
                }
            })
            .collect(),
        SurfaceDto::Window => sources::windows()
            .into_iter()
            .map(|each| {
                let id = window_id(each.window);
                found.insert(
                    id.clone(),
                    (
                        Target::Window(each.window),
                        sources::identity(each.window),
                        each.title.clone(),
                    ),
                );
                let window = each.window;
                NativeSourceDto {
                    thumbnail: thumbnail(&id, || sources::window_thumbnail(window)),
                    id,
                    surface: NativeSourceSurfaceDto::Window,
                    title: each.title,
                    number: None,
                    width: each.client.width().unsigned_abs(),
                    height: each.client.height().unsigned_abs(),
                    minimized: each.minimized,
                }
            })
            .collect(),
    };
    let mut kept = listed().lock_unpoisoned();
    kept.retain(|_, (target, _, _)| {
        !matches!(
            (surface, target),
            (SurfaceDto::Monitor, Target::Monitor(_)) | (SurfaceDto::Window, Target::Window(_))
        )
    });
    kept.extend(found);
    thumbnails()
        .lock_unpoisoned()
        .retain(|_, (at, _)| at.elapsed() < THUMBNAIL_FOR);
    list
}

/// The source `id` names, if the latest listing of `surface`'s kind had it
/// and it can still be shared.
pub(crate) fn chosen_source(surface: SurfaceDto, id: &str) -> Option<PickedSource> {
    let (target, listed_as, title) = listed().lock_unpoisoned().get(id)?.clone();
    let (width, height, bounds, number) = match (surface, target) {
        (SurfaceDto::Monitor, Target::Monitor(monitor)) => {
            let now = sources::monitors().into_iter().find(|each| {
                each.monitor.adapter == monitor.adapter && each.monitor.output == monitor.output
            })?;
            let desktop = now.monitor.desktop;
            // DXGI's desktop coordinates are physical pixels in this
            // per-monitor DPI aware process, as the window's own are.
            let bounds = super::MonitorBounds {
                position: Some((desktop.left, desktop.top)),
                width: desktop.width().max(1).unsigned_abs(),
                height: desktop.height().max(1).unsigned_abs(),
                scale_milli: None,
            };
            (
                desktop.width(),
                desktop.height(),
                Some(bounds),
                Some(now.number),
            )
        }
        (SurfaceDto::Window, Target::Window(window)) => {
            if !sources::still_listable(window) || sources::identity(window) != listed_as {
                return None;
            }
            let geometry = sources::geometry(window)?;
            (
                geometry.client.width(),
                geometry.client.height(),
                None,
                None,
            )
        }
        _ => return None,
    };
    if width <= 0 || height <= 0 {
        return None;
    }
    Some(PickedSource {
        surface,
        title,
        number,
        width: width.unsigned_abs(),
        height: height.unsigned_abs(),
        monitor: bounds,
        content: Arc::new(target),
    })
}

/// What a picked source captures.
pub(crate) fn target_of(source: &PickedSource) -> Option<Target> {
    source.content.downcast_ref::<Target>().copied()
}
