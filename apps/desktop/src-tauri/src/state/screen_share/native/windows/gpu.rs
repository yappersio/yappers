//! The native capture's GPU side on Windows: one D3D11 device on the
//! adapter of the shared monitor, the two sources -- DXGI Desktop
//! Duplication of a monitor and Windows Graphics Capture of a window -- and
//! the video processor that crops, scales and converts each picture to the
//! encoder's NV12, read back into memory.
//!
//! - A duplicated monitor keeps its last image in a texture of its own: once
//!   a duplicated frame is released, its image is gone, and a still screen
//!   delivers no new one. The pointer is not in the duplicated image; it is
//!   drawn into a copy of that image (`composed`), never into the kept one.
//! - A captured window keeps its last picture the same way. The frame pool is
//!   made again whenever the window's size changes. Where Windows lets the
//!   capture go without its yellow border (Windows 11), the window's capture
//!   can stand by while the crop runs: it keeps only its newest frame, so a
//!   switch back to it is instant and never shows an old picture.
//! - The video processor keeps the picture's aspect inside the encoder's
//!   size (black bars), so a window that changes size never stops the
//!   encoder.

use windows::{
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureAccess,
            GraphicsCaptureAccessKind, GraphicsCaptureItem, GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus,
    Win32::{
        Foundation::{HMODULE, HWND, LUID, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
                D3D11_SDK_VERSION, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0,
                D3D11_VIDEO_COLOR_YCbCrA, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
                D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
                D3D11_VIDEO_PROCESSOR_ROTATION_90, D3D11_VIDEO_PROCESSOR_ROTATION_180,
                D3D11_VIDEO_PROCESSOR_ROTATION_270, D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY,
                D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
                D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice,
                ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
                ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor,
                ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
                ID3D11VideoProcessorOutputView,
            },
            Dxgi::{
                Common::{
                    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
                },
                CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT,
                DXGI_ERROR_WAS_STILL_DRAWING, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_MOVE_RECT,
                DXGI_OUTDUPL_POINTER_SHAPE_INFO, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1,
                IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
            },
        },
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
        System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
        },
    },
    core::{Interface, Result},
};

use windows_future::AsyncStatus;

use super::pointer::{PointerPainter, Shape, shows_in};
use super::select::{Monitor, Rect, Rotation};

/// The rectangle of `rect` as Win32 has it.
const fn win32(rect: Rect) -> RECT {
    RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

/// Where a `source`-sized picture goes inside an `output`-sized one: as
/// large as fits, its aspect kept, centred, on even pixels.
pub(crate) fn letterbox(source: (i32, i32), output: (i32, i32)) -> Rect {
    let (source_width, source_height) = (f64::from(source.0.max(1)), f64::from(source.1.max(1)));
    let (output_width, output_height) = (f64::from(output.0), f64::from(output.1));
    let scale = (output_width / source_width).min(output_height / source_height);
    // Within `0..=output`: both are i32 sides.
    let width = ((source_width * scale).round() as i32).min(output.0) & !1;
    let height = ((source_height * scale).round() as i32).min(output.1) & !1;
    let left = ((output.0 - width) / 2) & !1;
    let top = ((output.1 - height) / 2) & !1;
    Rect::new(left, top, left + width, top + height)
}

/// The capture device's GPU scheduling priority: the highest DXGI allows.
const GPU_THREAD_PRIORITY: i32 = 7;

/// The performance counter now, in 100 ns units: the clock Desktop
/// Duplication's and Windows Graphics Capture's frame times are on.
pub(crate) fn qpc_now_100ns() -> Option<i64> {
    let (mut counter, mut frequency) = (0_i64, 0_i64);
    // SAFETY: out-values of two locals.
    unsafe {
        QueryPerformanceCounter(&mut counter).ok()?;
        QueryPerformanceFrequency(&mut frequency).ok()?;
    }
    qpc_to_100ns(counter, frequency)
}

/// `ticks` of a `frequency` Hz performance counter in 100 ns units.
pub(crate) fn qpc_to_100ns(ticks: i64, frequency: i64) -> Option<i64> {
    (frequency > 0).then(|| {
        i64::try_from(i128::from(ticks) * 10_000_000 / i128::from(frequency)).unwrap_or(i64::MAX)
    })
}

/// The performance counter's frequency.
fn qpc_frequency() -> i64 {
    let mut frequency = 0_i64;
    // SAFETY: an out-value of a local.
    let _ = unsafe { QueryPerformanceFrequency(&mut frequency) };
    frequency
}

/// The D3D11 device a capture runs on, with its video interfaces.
pub(crate) struct Gpu {
    pub(crate) device: ID3D11Device,
    pub(crate) context: ID3D11DeviceContext,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    adapter: IDXGIAdapter1,
    adapter_index: u32,
    /// Whether DXGI raised the device's GPU thread priority (it may refuse
    /// without elevation).
    pub(crate) priority_raised: bool,
}

impl Gpu {
    /// A device on the adapter numbered `adapter_index`.
    pub(crate) fn on_adapter(adapter_index: u32) -> Result<Self> {
        // SAFETY: plain DXGI/D3D11 creation calls with out-pointers to locals.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let adapter = factory.EnumAdapters1(adapter_index)?;
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device: ID3D11Device = device.ok_or_else(windows::core::Error::empty)?;
            let context: ID3D11DeviceContext = context.ok_or_else(windows::core::Error::empty)?;
            // Windows Graphics Capture and Media Foundation use the device from
            // threads of their own.
            if let Ok(multithread) = device.cast::<ID3D11Multithread>() {
                let _ = multithread.SetMultithreadProtected(true);
            }
            // A game that keeps the GPU busy must not starve the capture: its
            // work goes ahead of normal-priority work, as OBS's does.
            let priority_raised = match device.cast::<IDXGIDevice>() {
                Ok(dxgi) => match dxgi.SetGPUThreadPriority(GPU_THREAD_PRIORITY) {
                    Ok(()) => true,
                    Err(error) => {
                        tracing::info!(%error, "screen share: the GPU priority stays normal");
                        false
                    }
                },
                Err(_) => false,
            };
            Ok(Self {
                video_device: device.cast()?,
                video_context: context.cast()?,
                device,
                context,
                adapter,
                adapter_index,
                priority_raised,
            })
        }
    }

    /// The LUID of this device's adapter, which names its GPU to Media
    /// Foundation.
    pub(crate) fn adapter_luid(&self) -> Option<LUID> {
        // SAFETY: reads the description of an adapter this value owns.
        unsafe { self.adapter.GetDesc1() }
            .ok()
            .map(|desc| desc.AdapterLuid)
    }

    /// The monitors of this device's adapter, in desktop coordinates.
    pub(crate) fn monitors(&self) -> Vec<Monitor> {
        let mut monitors = Vec::new();
        for output in 0.. {
            // SAFETY: enumerating the outputs of an adapter this value owns.
            let Ok(found) = (unsafe { self.adapter.EnumOutputs(output) }) else {
                break;
            };
            // SAFETY: as above.
            let Ok(desc) = (unsafe { found.GetDesc() }) else {
                continue;
            };
            if !desc.AttachedToDesktop.as_bool() {
                continue;
            }
            let rect = desc.DesktopCoordinates;
            monitors.push(Monitor {
                output,
                adapter: self.adapter_index,
                desktop: Rect::new(rect.left, rect.top, rect.right, rect.bottom),
                rotation: Rotation::of_dxgi(desc.Rotation.0),
            });
        }
        monitors
    }

    /// A BGRA texture of `width` x `height` the video processor can read.
    fn picture_texture(&self, width: u32, height: u32) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let mut texture = None;
        // SAFETY: a texture description and an out-pointer to a local.
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut texture))?
        };
        texture.ok_or_else(windows::core::Error::empty)
    }

    /// A copy of `texture`, made again whenever its size changes.
    fn keep(&self, texture: &ID3D11Texture2D, kept: &mut Option<ID3D11Texture2D>) -> Result<()> {
        let size = texture_size(texture);
        if kept.as_ref().map(texture_size) != Some(size) {
            *kept = Some(self.picture_texture(size.0, size.1)?);
        }
        if let Some(kept) = kept.as_ref() {
            // SAFETY: two textures of the same size and format on this device.
            unsafe { self.context.CopyResource(kept, texture) };
        }
        Ok(())
    }
}

pub(crate) fn texture_size(texture: &ID3D11Texture2D) -> (u32, u32) {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: reads the description of a live texture.
    unsafe { texture.GetDesc(&mut desc) };
    (desc.Width, desc.Height)
}

/// What a source's poll found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Polled {
    /// A new picture (or a pointer that moved) inside the shared region.
    pub(crate) fresh: bool,
    /// When the new picture was presented, on the performance counter in
    /// 100 ns units; `None` when the source did not say.
    pub(crate) presented_100ns: Option<i64>,
}

// -- Desktop Duplication --

/// The pointer as the duplicated monitor last told it.
#[derive(Default)]
struct Pointer {
    visible: bool,
    x: i32,
    y: i32,
    shape: Option<(DXGI_OUTDUPL_POINTER_SHAPE_INFO, Vec<u8>)>,
    /// Counts the shapes, so the painter uploads a new one only.
    serial: u64,
}

/// One monitor's Desktop Duplication.
pub(crate) struct Duplicator {
    pub(crate) monitor: Monitor,
    duplication: IDXGIOutputDuplication,
    /// The last image of the monitor, kept past its frame.
    last: Option<ID3D11Texture2D>,
    /// The last image with the pointer drawn in.
    composed: Option<ID3D11Texture2D>,
    pointer: Pointer,
    /// Draws the pointer on the GPU; `None` until first needed, and for good
    /// on a device where it could not be made (the picture then goes
    /// without it).
    painter: Option<Result<PointerPainter>>,
}

impl Duplicator {
    /// The duplication of `monitor`, an output of `gpu`'s adapter.
    pub(crate) fn new(gpu: &Gpu, monitor: Monitor) -> Result<Self> {
        // SAFETY: duplicating an output of the device's own adapter.
        let duplication = unsafe {
            let output: IDXGIOutput1 = gpu.adapter.EnumOutputs(monitor.output)?.cast()?;
            output.DuplicateOutput(&gpu.device).inspect_err(|error| {
                tracing::debug!(%error, adapter = monitor.adapter, output = monitor.output, "screen share: IDXGIOutput1::DuplicateOutput failed");
            })?
        };
        Ok(Self {
            monitor,
            duplication,
            last: None,
            composed: None,
            pointer: Pointer::default(),
            painter: None,
        })
    }

    /// Takes the newest duplicated frame, if one came; `region` is the
    /// monitor-relative part that is shared. Access lost (a mode change, the
    /// secure desktop) is an error: the caller makes the duplication again.
    pub(crate) fn poll(&mut self, gpu: &Gpu, region: Rect) -> Result<Polled> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        // SAFETY: out-pointers to locals; the frame is released below.
        let acquired = unsafe {
            self.duplication
                .AcquireNextFrame(0, &mut info, &mut resource)
        };
        match acquired {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(Polled::default()),
            Err(error) => return Err(error),
        }
        let taken = self.take(gpu, &info, resource, region);
        // SAFETY: releases the frame acquired above.
        let released = unsafe { self.duplication.ReleaseFrame() };
        let polled = taken?;
        released?;
        Ok(polled)
    }

    fn take(
        &mut self,
        gpu: &Gpu,
        info: &DXGI_OUTDUPL_FRAME_INFO,
        resource: Option<IDXGIResource>,
        region: Rect,
    ) -> Result<Polled> {
        let mut fresh = false;
        let mut presented_100ns = None;
        if info.LastPresentTime != 0
            && info.AccumulatedFrames > 0
            && let Some(resource) = resource
        {
            let texture: ID3D11Texture2D = resource.cast()?;
            gpu.keep(&texture, &mut self.last)?;
            fresh = self.changed_inside(info, region);
            presented_100ns = qpc_to_100ns(info.LastPresentTime, qpc_frequency());
        }
        if info.LastMouseUpdateTime != 0 {
            let position = info.PointerPosition;
            let moved = self.pointer.visible != position.Visible.as_bool()
                || self.pointer.x != position.Position.x
                || self.pointer.y != position.Position.y;
            self.pointer.visible = position.Visible.as_bool();
            self.pointer.x = position.Position.x;
            self.pointer.y = position.Position.y;
            if info.PointerShapeBufferSize > 0 {
                let mut buffer = vec![0_u8; info.PointerShapeBufferSize as usize];
                let mut needed = 0;
                let mut shape = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
                // SAFETY: a buffer of the size the frame announced.
                let read = unsafe {
                    self.duplication.GetFramePointerShape(
                        info.PointerShapeBufferSize,
                        buffer.as_mut_ptr().cast(),
                        &mut needed,
                        &mut shape,
                    )
                };
                if read.is_ok() {
                    self.pointer.shape = Some((shape, buffer));
                    self.pointer.serial += 1;
                }
            }
            fresh |= moved && region.overlaps(self.pointer_rect().unwrap_or_default());
        }
        Ok(Polled {
            fresh,
            presented_100ns,
        })
    }

    /// Whether the frame's dirty or moved rectangles touch `region`; true
    /// when they cannot be read.
    fn changed_inside(&self, info: &DXGI_OUTDUPL_FRAME_INFO, region: Rect) -> bool {
        if info.TotalMetadataBufferSize == 0 {
            return true;
        }
        let size = info.TotalMetadataBufferSize as usize;
        let mut moves =
            vec![DXGI_OUTDUPL_MOVE_RECT::default(); size / size_of::<DXGI_OUTDUPL_MOVE_RECT>() + 1];
        let mut needed = 0;
        // SAFETY: a buffer of at least the announced size.
        let moved = unsafe {
            self.duplication.GetFrameMoveRects(
                (moves.len() * size_of::<DXGI_OUTDUPL_MOVE_RECT>()) as u32,
                moves.as_mut_ptr(),
                &mut needed,
            )
        };
        if moved.is_err() {
            return true;
        }
        let moves = &moves[..needed as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>()];
        if moves.iter().any(|each| {
            let rect = each.DestinationRect;
            region.overlaps(Rect::new(rect.left, rect.top, rect.right, rect.bottom))
        }) {
            return true;
        }
        let mut dirty = vec![RECT::default(); size / size_of::<RECT>() + 1];
        // SAFETY: as above.
        let read = unsafe {
            self.duplication.GetFrameDirtyRects(
                (dirty.len() * size_of::<RECT>()) as u32,
                dirty.as_mut_ptr(),
                &mut needed,
            )
        };
        if read.is_err() {
            return true;
        }
        dirty[..needed as usize / size_of::<RECT>()]
            .iter()
            .any(|rect| region.overlaps(Rect::new(rect.left, rect.top, rect.right, rect.bottom)))
    }

    /// Where the pointer is drawn, monitor-relative; `None` when hidden.
    fn pointer_rect(&self) -> Option<Rect> {
        let (shape, _) = self.pointer.shape.as_ref()?;
        if !self.pointer.visible {
            return None;
        }
        let height = if shape.Type == 1 {
            shape.Height / 2
        } else {
            shape.Height
        };
        Some(Rect::new(
            self.pointer.x,
            self.pointer.y,
            self.pointer.x + shape.Width as i32,
            self.pointer.y + height as i32,
        ))
    }

    /// Whether the duplication has delivered an image yet.
    pub(crate) fn has_picture(&self) -> bool {
        self.last.is_some()
    }

    /// The last image with the pointer drawn in; `None` before the first.
    pub(crate) fn picture(&mut self, gpu: &Gpu) -> Result<Option<ID3D11Texture2D>> {
        let Some(last) = self.last.clone() else {
            return Ok(None);
        };
        let Some(pointer) = self.pointer_rect() else {
            return Ok(Some(last));
        };
        if !shows_in(pointer, texture_size(&last)) {
            return Ok(Some(last));
        }
        let painter = self.painter.get_or_insert_with(|| {
            PointerPainter::new(gpu).inspect_err(|error| {
                tracing::warn!(%error, "screen share: the pointer cannot be drawn");
            })
        });
        let (Ok(painter), Some((shape, bits))) = (painter, self.pointer.shape.as_ref()) else {
            return Ok(Some(last));
        };
        gpu.keep(&last, &mut self.composed)?;
        let Some(composed) = self.composed.clone() else {
            return Ok(Some(last));
        };
        let shape = Shape {
            kind: shape.Type,
            width: shape.Width,
            height: shape.Height,
            pitch: shape.Pitch,
            bits,
        };
        painter.draw(
            gpu,
            &composed,
            (pointer.left, pointer.top),
            self.pointer.serial,
            shape,
        )?;
        Ok(Some(composed))
    }
}

// -- Windows Graphics Capture of a window --

/// How long the request to capture without the border is waited for.
const BORDERLESS_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Windows' answer to the request to capture without the yellow border, once
/// it gave one (Windows 11; Windows 10 has no such access and always draws it).
static BORDERLESS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
/// A request is out.
static ASKING_BORDERLESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Asks Windows, on a thread of its own, whether this app may capture
/// without the border; called when a window share starts, so no capture
/// thread ever waits for the answer. Only an answer is kept: a request that
/// timed out or was cancelled is asked again at the next share.
pub(crate) fn ask_borderless() {
    if BORDERLESS.get().is_some()
        || ASKING_BORDERLESS.swap(true, std::sync::atomic::Ordering::AcqRel)
    {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("share-borderless".into())
        .spawn(|| {
            // SAFETY: plain COM initialization of this thread, balanced below.
            let joined = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            if let Some(answer) = request_borderless() {
                let _ = BORDERLESS.set(answer);
            }
            if joined {
                // SAFETY: balances the successful CoInitializeEx above.
                unsafe { CoUninitialize() };
            }
            ASKING_BORDERLESS.store(false, std::sync::atomic::Ordering::Release);
        });
    if spawned.is_err() {
        ASKING_BORDERLESS.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Windows' answer to the borderless request; `None` without one (timed
/// out, cancelled).
fn request_borderless() -> Option<bool> {
    // No such access (Windows 10): an answer.
    let Ok(asked) =
        GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
    else {
        return Some(false);
    };
    let deadline = std::time::Instant::now() + BORDERLESS_WAIT;
    loop {
        match asked.Status() {
            Ok(AsyncStatus::Completed) => {
                return Some(
                    asked
                        .GetResults()
                        .is_ok_and(|status| status == AppCapabilityAccessStatus::Allowed),
                );
            }
            Ok(AsyncStatus::Error) => return Some(false),
            Ok(AsyncStatus::Started) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = asked.Cancel();
                return None;
            }
        }
    }
}

/// Whether a window capture may go without the border now: only once
/// Windows said so ([`ask_borderless`]).
fn borderless_allowed() -> bool {
    BORDERLESS.get().copied().unwrap_or(false)
}

/// One window's capture.
pub(crate) struct WindowSource {
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    device: IDirect3DDevice,
    size: SizeInt32,
    last: Option<ID3D11Texture2D>,
    /// It draws no border, so it may stand by while the crop runs.
    borderless: bool,
    /// The newest frame that came while it stood by, not read yet.
    pending: Option<Direct3D11CaptureFrame>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowFrame {
    Empty,
    Resize,
    Ready,
}

fn window_frame(pool: SizeInt32, content: SizeInt32) -> WindowFrame {
    if content.Width <= 0 || content.Height <= 0 {
        WindowFrame::Empty
    } else if content.Width != pool.Width || content.Height != pool.Height {
        WindowFrame::Resize
    } else {
        WindowFrame::Ready
    }
}

impl WindowSource {
    /// The capture of `window` on `gpu`'s device.
    pub(crate) fn new(gpu: &Gpu, window: HWND) -> Result<Self> {
        // SAFETY: WinRT interop with a window handle and this device.
        let (item, device) = unsafe {
            let interop =
                windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = interop.CreateForWindow(window)?;
            let dxgi: IDXGIDevice = gpu.device.cast()?;
            let device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
            (item, device)
        };
        let size = item.Size()?;
        if size.Width <= 0 || size.Height <= 0 {
            tracing::warn!("screen share: window has no capturable area");
            return Err(windows::core::Error::empty());
        }
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        // Windows 10 2004 and later; older ones show the pointer anyway.
        let _ = session.SetIsCursorCaptureEnabled(true);
        let borderless = borderless_allowed() && session.SetIsBorderRequired(false).is_ok();
        session.StartCapture()?;
        Ok(Self {
            _item: item,
            pool,
            session,
            device,
            size,
            last: None,
            borderless,
            pending: None,
        })
    }

    /// Whether it draws no border: it may stand by while the crop runs.
    pub(crate) const fn borderless(&self) -> bool {
        self.borderless
    }

    /// The newest frame in the pool, the older ones handed back to it.
    fn newest(&mut self) -> Option<Direct3D11CaptureFrame> {
        let mut newest = self.pending.take();
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            if let Some(older) = newest.replace(frame) {
                let _ = older.Close();
            }
        }
        newest
    }

    /// While the crop runs: keeps only the newest frame, unread, and forgets
    /// the last picture, so the first picture after a switch is a new one.
    pub(crate) fn stand_by(&mut self) {
        self.pending = self.newest();
        self.last = None;
    }

    /// Takes the newest captured frame, if one came.
    pub(crate) fn poll(&mut self, gpu: &Gpu) -> Result<Polled> {
        let Some(frame) = self.newest() else {
            return Ok(Polled::default());
        };
        let content = frame.ContentSize()?;
        match window_frame(self.size, content) {
            WindowFrame::Empty => {
                frame.Close()?;
                return Ok(Polled::default());
            }
            WindowFrame::Resize => {
                // This surface is still the old pool's size. Release it
                // before Recreate and never copy its clipped or unused area.
                frame.Close()?;
                self.pool
                    .Recreate(
                        &self.device,
                        DirectXPixelFormat::B8G8R8A8UIntNormalized,
                        2,
                        content,
                    )
                    .inspect_err(|error| {
                        tracing::warn!(%error, width = content.Width, height = content.Height,
                        "screen share: frame pool recreation failed");
                    })?;
                self.size = content;
                self.last = None;
                return Ok(Polled::default());
            }
            WindowFrame::Ready => {}
        }
        let presented_100ns = frame.SystemRelativeTime().ok().map(|time| time.Duration);
        // SAFETY: the frame's surface is a D3D11 texture of this device.
        let texture: ID3D11Texture2D = unsafe {
            frame
                .Surface()?
                .cast::<IDirect3DDxgiInterfaceAccess>()?
                .GetInterface()?
        };
        gpu.keep(&texture, &mut self.last)?;
        drop(texture);
        frame.Close()?;
        Ok(Polled {
            fresh: true,
            presented_100ns,
        })
    }

    /// The last captured picture; `None` before the first.
    pub(crate) fn picture(&self) -> Option<ID3D11Texture2D> {
        self.last.clone()
    }
}

impl Drop for WindowSource {
    fn drop(&mut self) {
        if let Some(frame) = self.pending.take() {
            let _ = frame.Close();
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

// -- Crop, scale and convert --

/// One NV12 picture in memory: the luma plane, then the chroma plane, rows
/// packed.
#[derive(Debug, Default)]
pub(crate) struct Nv12 {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) data: Vec<u8>,
}

/// How many NV12 pictures the converter writes in turn: a hardware encoder
/// that takes textures still reads the older ones.
const OUTPUT_SLOTS: usize = 4;
/// How many pictures may wait to be read back: one read 1-2 steps after its
/// conversion has finished on the GPU, so the read never waits for it.
pub(crate) const READBACK_SLOTS: usize = 3;

/// The pictures waiting to be read back, oldest first, each in its own
/// staging slot with what the capture tagged it with (pure bookkeeping).
#[derive(Debug)]
pub(crate) struct ReadbackRing<T> {
    waiting: std::collections::VecDeque<(usize, T)>,
    next: usize,
    slots: usize,
}

impl<T> ReadbackRing<T> {
    pub(crate) fn new(slots: usize) -> Self {
        Self {
            waiting: std::collections::VecDeque::new(),
            next: 0,
            slots: slots.max(1),
        }
    }

    /// The slot a new picture goes to. A full ring gives its oldest picture
    /// up first: it is never read, and a newer one takes its place.
    pub(crate) fn submit(&mut self, tag: T) -> (usize, Option<T>) {
        let dropped = (self.waiting.len() >= self.slots)
            .then(|| self.waiting.pop_front().map(|(_, tag)| tag))
            .flatten();
        let slot = self.next;
        self.next = (self.next + 1) % self.slots;
        self.waiting.push_back((slot, tag));
        (slot, dropped)
    }

    /// The oldest picture waiting, whether a read must wait for it (the ring
    /// is full, so the next submit would give it up), and its tag.
    pub(crate) fn oldest(&self) -> Option<(usize, bool, T)>
    where
        T: Copy,
    {
        self.waiting
            .front()
            .map(|(slot, tag)| (*slot, self.waiting.len() >= self.slots, *tag))
    }

    /// The oldest picture was read: its tag.
    pub(crate) fn read(&mut self) -> Option<T> {
        self.waiting.pop_front().map(|(_, tag)| tag)
    }
}

/// The video processor of one capture's output size, the pictures it writes
/// in turn, and their read back into memory for an encoder that takes none.
pub(crate) struct Converter {
    width: u32,
    height: u32,
    outputs: Vec<ID3D11Texture2D>,
    /// The output slot written last.
    current: usize,
    staging: Vec<ID3D11Texture2D>,
    /// The processor for the input size it was made for.
    processor: Option<Processor>,
}

struct Processor {
    input: (u32, u32),
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    /// One view of each output slot.
    output_views: Vec<ID3D11VideoProcessorOutputView>,
    /// The input view of the texture it was made for.
    input_view: Option<(ID3D11Texture2D, ID3D11VideoProcessorInputView)>,
}

/// RGB at full range in.
const RGB_FULL: D3D11_VIDEO_PROCESSOR_COLOR_SPACE =
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
/// BT.709 YCbCr at studio range (16-235) out: `YCbCr_Matrix` 1, `Nominal_Range` 1.
/// The encoder signals the same in the stream (`encoder::COLOR`).
const YCBCR_709_STUDIO: D3D11_VIDEO_PROCESSOR_COLOR_SPACE = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
    _bitfield: (1 << 2) | (1 << 4),
};

impl Converter {
    /// The converter to `width` x `height` NV12 on `gpu`.
    pub(crate) fn new(gpu: &Gpu, width: u32, height: u32) -> Result<Self> {
        let texture = |usage, bind: u32, cpu: u32| -> Result<ID3D11Texture2D> {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: usage,
                BindFlags: bind,
                CPUAccessFlags: cpu,
                ..Default::default()
            };
            let mut texture = None;
            // SAFETY: a texture description and an out-pointer to a local.
            unsafe {
                gpu.device
                    .CreateTexture2D(&desc, None, Some(&mut texture))?
            };
            texture.ok_or_else(windows::core::Error::empty)
        };
        let outputs = (0..OUTPUT_SLOTS)
            .map(|_| texture(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0))
            .collect::<Result<Vec<_>>>()?;
        let staging = (0..READBACK_SLOTS)
            .map(|_| texture(D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            width,
            height,
            outputs,
            current: 0,
            staging,
            processor: None,
        })
    }

    fn processor_for(&mut self, gpu: &Gpu, input: (u32, u32)) -> Result<&mut Processor> {
        if self.processor.as_ref().map(|each| each.input) != Some(input) {
            let rate = DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            };
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: input.0,
                InputHeight: input.1,
                OutputFrameRate: rate,
                OutputWidth: self.width,
                OutputHeight: self.height,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            // SAFETY: video-processor creation on this device; out-pointers to locals.
            let processor = unsafe {
                let enumerator = gpu.video_device.CreateVideoProcessorEnumerator(&content)?;
                let processor = gpu.video_device.CreateVideoProcessor(&enumerator, 0)?;
                let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                    },
                };
                let mut output_views = Vec::with_capacity(self.outputs.len());
                for output in &self.outputs {
                    let mut view = None;
                    gpu.video_device.CreateVideoProcessorOutputView(
                        output,
                        &enumerator,
                        &desc,
                        Some(&mut view),
                    )?;
                    output_views.push(view.ok_or_else(windows::core::Error::empty)?);
                }
                let context = &gpu.video_context;
                context.VideoProcessorSetStreamFrameFormat(
                    &processor,
                    0,
                    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                );
                context.VideoProcessorSetStreamColorSpace(&processor, 0, &RGB_FULL);
                context.VideoProcessorSetOutputColorSpace(&processor, &YCBCR_709_STUDIO);
                context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
                let black = D3D11_VIDEO_COLOR {
                    Anonymous: D3D11_VIDEO_COLOR_0 {
                        YCbCr: D3D11_VIDEO_COLOR_YCbCrA {
                            Y: 16.0 / 255.0,
                            Cb: 0.5,
                            Cr: 0.5,
                            A: 1.0,
                        },
                    },
                };
                context.VideoProcessorSetOutputBackgroundColor(&processor, true, &black);
                Processor {
                    input,
                    enumerator,
                    processor,
                    output_views,
                    input_view: None,
                }
            };
            self.processor = Some(processor);
        }
        self.processor
            .as_mut()
            .ok_or_else(windows::core::Error::empty)
    }

    /// Crops `texture` to `rect`, turns it upright from `rotation` (a
    /// rotated monitor's duplicated image), scales it into the next output
    /// slot keeping its aspect, and converts it to NV12 on the GPU.
    pub(crate) fn convert(
        &mut self,
        gpu: &Gpu,
        texture: &ID3D11Texture2D,
        rect: Rect,
        rotation: Rotation,
    ) -> Result<bool> {
        let size = texture_size(texture);
        let bounds = Rect::new(0, 0, size.0 as i32, size.1 as i32);
        let source = rect.clamped(bounds);
        if source.is_empty() {
            // Geometry can lead a swapchain resize. No output slot was
            // written, so the caller must not send its old contents.
            return Ok(false);
        }
        let upright = if rotation.swaps_sides() {
            (source.height(), source.width())
        } else {
            (source.width(), source.height())
        };
        let destination = letterbox(upright, (self.width as i32, self.height as i32));
        let (width, height) = (self.width, self.height);
        let slot = (self.current + 1) % self.outputs.len();
        let processor = self.processor_for(gpu, size)?;
        let same = processor
            .input_view
            .as_ref()
            .is_some_and(|(kept, _)| kept.as_raw() == texture.as_raw());
        if !same {
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: 0,
                    },
                },
            };
            let mut view = None;
            // SAFETY: an input view of a texture of this device.
            unsafe {
                gpu.video_device.CreateVideoProcessorInputView(
                    texture,
                    &processor.enumerator,
                    &desc,
                    Some(&mut view),
                )?;
            }
            processor.input_view = Some((
                texture.clone(),
                view.ok_or_else(windows::core::Error::empty)?,
            ));
        }
        let Some((_, input_view)) = processor.input_view.as_ref() else {
            return Ok(false);
        };
        let target = win32(Rect::new(0, 0, width as i32, height as i32));
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: std::mem::ManuallyDrop::new(Some(input_view.clone())),
            ..Default::default()
        };
        let streams = [stream];
        // SAFETY: one stream with a live input view into this processor's output view.
        let blitted = unsafe {
            let context = &gpu.video_context;
            context.VideoProcessorSetStreamSourceRect(
                &processor.processor,
                0,
                true,
                Some(&win32(source)),
            );
            // The duplicated image is in the monitor's native orientation:
            // turned back by the rest of the turn the desktop has.
            let turn = match rotation {
                Rotation::None => D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY,
                Rotation::Quarter => D3D11_VIDEO_PROCESSOR_ROTATION_270,
                Rotation::Half => D3D11_VIDEO_PROCESSOR_ROTATION_180,
                Rotation::ThreeQuarters => D3D11_VIDEO_PROCESSOR_ROTATION_90,
            };
            context.VideoProcessorSetStreamRotation(
                &processor.processor,
                0,
                rotation != Rotation::None,
                turn,
            );
            context.VideoProcessorSetStreamDestRect(
                &processor.processor,
                0,
                true,
                Some(&win32(destination)),
            );
            context.VideoProcessorSetOutputTargetRect(&processor.processor, true, Some(&target));
            context.VideoProcessorBlt(
                &processor.processor,
                &processor.output_views[slot],
                0,
                &streams,
            )
        };
        let [stream] = streams;
        drop(std::mem::ManuallyDrop::into_inner(stream.pInputSurface));
        blitted?;
        self.current = slot;
        Ok(true)
    }

    /// The picture converted last, on the GPU.
    pub(crate) fn output(&self) -> &ID3D11Texture2D {
        &self.outputs[self.current]
    }

    /// Copies the picture converted last into staging slot `slot`, to be read
    /// once the GPU is done with it.
    pub(crate) fn submit(&self, gpu: &Gpu, slot: usize) {
        // SAFETY: copies between two NV12 textures of the same size.
        unsafe {
            gpu.context
                .CopyResource(&self.staging[slot], &self.outputs[self.current]);
            // Sent to the GPU now, so it is done by the time it is read.
            gpu.context.Flush();
        }
    }

    /// Reads staging slot `slot` into `into`: `false` when the GPU has not
    /// finished it yet and `wait` is off, so the read never stalls the step
    /// on a GPU busy with another app's work.
    pub(crate) fn read(&self, gpu: &Gpu, slot: usize, wait: bool, into: &mut Nv12) -> Result<bool> {
        let (width, height) = (self.width as usize, self.height as usize);
        let staging = &self.staging[slot];
        let flags = if wait {
            0
        } else {
            D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: maps a staging texture of this device for reading.
        match unsafe {
            gpu.context
                .Map(staging, 0, D3D11_MAP_READ, flags, Some(&mut mapped))
        } {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAS_STILL_DRAWING => return Ok(false),
            Err(error) => return Err(error),
        }
        into.width = self.width;
        into.height = self.height;
        into.data.resize(width * height * 3 / 2, 0);
        // SAFETY: the mapped memory is read only until Unmap, within the
        // planes' rows.
        unsafe {
            let pitch = mapped.RowPitch as usize;
            let base = mapped.pData.cast::<u8>();
            for row in 0..height + height / 2 {
                let source = std::slice::from_raw_parts(base.add(row * pitch), width);
                into.data[row * width..(row + 1) * width].copy_from_slice(source);
            }
            gpu.context.Unmap(staging, 0);
        }
        Ok(true)
    }
}

/// Whether a poll error means the duplication must be made again.
pub(crate) fn access_lost(error: &windows::core::Error) -> bool {
    error.code() == DXGI_ERROR_ACCESS_LOST
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_resize_drops_the_old_pool_frame_and_ignores_minimized_sizes() {
        let size = |width, height| SizeInt32 {
            Width: width,
            Height: height,
        };
        let old = size(1280, 720);
        let fullscreen = size(1920, 1080);
        assert_eq!(window_frame(old, size(0, 720)), WindowFrame::Empty);
        assert_eq!(window_frame(old, size(1280, 0)), WindowFrame::Empty);
        assert_eq!(window_frame(old, fullscreen), WindowFrame::Resize);
        assert_eq!(window_frame(fullscreen, fullscreen), WindowFrame::Ready);
        assert_eq!(window_frame(fullscreen, old), WindowFrame::Resize);
    }

    #[test]
    fn a_picture_is_letterboxed_into_the_output_keeping_its_aspect() {
        assert_eq!(
            letterbox((1920, 1080), (1920, 1080)),
            Rect::new(0, 0, 1920, 1080)
        );
        // A 4:3 window into 16:9: bars left and right.
        assert_eq!(
            letterbox((800, 600), (1280, 720)),
            Rect::new(160, 0, 1120, 720)
        );
        // A wide strip: bars above and below, even sides.
        assert_eq!(
            letterbox((1000, 101), (1280, 720)),
            Rect::new(0, 296, 1280, 424)
        );
    }

    #[test]
    fn performance_counter_ticks_turn_into_100_ns() {
        assert_eq!(qpc_to_100ns(10_000_000, 10_000_000), Some(10_000_000));
        assert_eq!(qpc_to_100ns(3, 3_000_000), Some(10));
        assert_eq!(qpc_to_100ns(5, 0), None);
    }

    #[test]
    fn a_full_readback_ring_waits_for_its_oldest_and_reads_in_order() {
        let mut ring = ReadbackRing::new(3);
        assert_eq!(ring.oldest(), None);
        assert_eq!(ring.submit('a'), (0, None));
        assert_eq!(ring.oldest(), Some((0, false, 'a')));
        assert_eq!(ring.submit('b'), (1, None));
        assert_eq!(ring.submit('c'), (2, None));
        // Full: a read must wait for the oldest.
        assert_eq!(ring.oldest(), Some((0, true, 'a')));
        assert_eq!(ring.read(), Some('a'));
        assert_eq!(ring.oldest(), Some((1, false, 'b')));
        assert_eq!(ring.submit('d'), (0, None));
        // Full again and not read: the oldest is given up for the newest.
        assert_eq!(ring.submit('e'), (1, Some('b')));
        assert_eq!(ring.read(), Some('c'));
        assert_eq!(ring.read(), Some('d'));
        assert_eq!(ring.read(), Some('e'));
        assert_eq!(ring.read(), None);
        assert_eq!(ring.oldest(), None);
    }
}
