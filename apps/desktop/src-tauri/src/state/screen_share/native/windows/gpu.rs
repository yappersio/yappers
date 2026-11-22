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
//!   made again whenever the window's size changes.
//! - The video processor keeps the picture's aspect inside the encoder's
//!   size (black bars), so a window that changes size never stops the
//!   encoder.

use windows::{
    Graphics::{
        Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::{HMODULE, HWND, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
                D3D11_CPU_ACCESS_READ, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ, D3D11_MAP_READ_WRITE,
                D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
                D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIDEO_COLOR,
                D3D11_VIDEO_COLOR_0, D3D11_VIDEO_COLOR_YCbCrA,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
                D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_ROTATION_90,
                D3D11_VIDEO_PROCESSOR_ROTATION_180, D3D11_VIDEO_PROCESSOR_ROTATION_270,
                D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY, D3D11_VIDEO_PROCESSOR_STREAM,
                D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
                D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice, ID3D11Device,
                ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext,
                ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
                ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
            },
            Dxgi::{
                Common::{
                    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
                },
                CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT,
                DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_MOVE_RECT, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
                IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
                IDXGIResource,
            },
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
        },
    },
    core::{Interface, Result},
};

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

/// The D3D11 device a capture runs on, with its video interfaces.
pub(crate) struct Gpu {
    pub(crate) device: ID3D11Device,
    pub(crate) context: ID3D11DeviceContext,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    adapter: IDXGIAdapter1,
    adapter_index: u32,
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
            Ok(Self {
                video_device: device.cast()?,
                video_context: context.cast()?,
                device,
                context,
                adapter,
                adapter_index,
            })
        }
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
}

// -- Desktop Duplication --

/// The pointer as the duplicated monitor last told it.
#[derive(Default)]
struct Pointer {
    visible: bool,
    x: i32,
    y: i32,
    shape: Option<(DXGI_OUTDUPL_POINTER_SHAPE_INFO, Vec<u8>)>,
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
    /// The pointer's patch, read, blended and written back.
    patch: Option<ID3D11Texture2D>,
}

impl Duplicator {
    /// The duplication of `monitor`, an output of `gpu`'s adapter.
    pub(crate) fn new(gpu: &Gpu, monitor: Monitor) -> Result<Self> {
        // SAFETY: duplicating an output of the device's own adapter.
        let duplication = unsafe {
            let output: IDXGIOutput1 = gpu.adapter.EnumOutputs(monitor.output)?.cast()?;
            output.DuplicateOutput(&gpu.device)?
        };
        Ok(Self {
            monitor,
            duplication,
            last: None,
            composed: None,
            pointer: Pointer::default(),
            patch: None,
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
        if info.LastPresentTime != 0
            && info.AccumulatedFrames > 0
            && let Some(resource) = resource
        {
            let texture: ID3D11Texture2D = resource.cast()?;
            gpu.keep(&texture, &mut self.last)?;
            fresh = self.changed_inside(info, region);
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
                }
            }
            fresh |= moved && region.overlaps(self.pointer_rect().unwrap_or_default());
        }
        Ok(Polled { fresh })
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
        let (width, height) = texture_size(&last);
        let bounds = Rect::new(0, 0, width as i32, height as i32);
        let visible = pointer.clamped(bounds);
        if visible.is_empty() {
            return Ok(Some(last));
        }
        gpu.keep(&last, &mut self.composed)?;
        let Some(composed) = self.composed.clone() else {
            return Ok(Some(last));
        };
        self.draw_pointer(gpu, &composed, pointer, visible)?;
        Ok(Some(composed))
    }

    /// Blends the pointer's shape into `target` at `pointer` (cut to `visible`).
    fn draw_pointer(
        &mut self,
        gpu: &Gpu,
        target: &ID3D11Texture2D,
        pointer: Rect,
        visible: Rect,
    ) -> Result<()> {
        let Some((shape, bits)) = self.pointer.shape.as_ref() else {
            return Ok(());
        };
        let (patch_width, patch_height) = (visible.width() as u32, visible.height() as u32);
        if self.patch.as_ref().map(texture_size) != Some((patch_width, patch_height)) {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: patch_width,
                Height: patch_height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: (D3D11_CPU_ACCESS_READ.0 | D3D11_CPU_ACCESS_WRITE.0) as u32,
                ..Default::default()
            };
            let mut patch = None;
            // SAFETY: a texture description and an out-pointer to a local.
            unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut patch))? };
            self.patch = patch;
        }
        let Some(patch) = self.patch.as_ref() else {
            return Ok(());
        };
        let region = D3D11_BOX {
            left: visible.left as u32,
            top: visible.top as u32,
            front: 0,
            right: visible.right as u32,
            bottom: visible.bottom as u32,
            back: 1,
        };
        // SAFETY: copies between textures of this device inside their bounds;
        // the mapped memory is used only between Map and Unmap.
        unsafe {
            gpu.context
                .CopySubresourceRegion(patch, 0, 0, 0, 0, target, 0, Some(&region));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context
                .Map(patch, 0, D3D11_MAP_READ_WRITE, 0, Some(&mut mapped))?;
            let pixels = std::slice::from_raw_parts_mut(
                mapped.pData.cast::<u8>(),
                mapped.RowPitch as usize * patch_height as usize,
            );
            blend_pointer(
                pixels,
                mapped.RowPitch as usize,
                (visible.left - pointer.left, visible.top - pointer.top),
                (patch_width, patch_height),
                shape,
                bits,
            );
            gpu.context.Unmap(patch, 0);
            gpu.context.CopySubresourceRegion(
                target,
                0,
                visible.left as u32,
                visible.top as u32,
                0,
                patch,
                0,
                None,
            );
        }
        Ok(())
    }
}

/// Blends a pointer `shape` (`bits` as Desktop Duplication hands it) into a
/// BGRA patch of `size` whose top-left is `offset` inside the shape.
pub(crate) fn blend_pointer(
    pixels: &mut [u8],
    pitch: usize,
    offset: (i32, i32),
    size: (u32, u32),
    shape: &DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    bits: &[u8],
) {
    const MONOCHROME: u32 = 1;
    const COLOR: u32 = 2;
    let shape_pitch = shape.Pitch as usize;
    let mono_height = shape.Height as usize / 2;
    for row in 0..size.1 as usize {
        let shape_row = row + offset.1 as usize;
        for column in 0..size.0 as usize {
            let shape_column = column + offset.0 as usize;
            let at = row * pitch + column * 4;
            let Some(pixel) = pixels.get_mut(at..at + 4) else {
                continue;
            };
            if shape.Type == MONOCHROME {
                let byte = shape_column / 8;
                let bit = 0x80_u8 >> (shape_column % 8);
                let and = bits
                    .get(shape_row * shape_pitch + byte)
                    .is_some_and(|value| value & bit != 0);
                let xor = bits
                    .get((shape_row + mono_height) * shape_pitch + byte)
                    .is_some_and(|value| value & bit != 0);
                for channel in &mut pixel[..3] {
                    let kept = if and { *channel } else { 0 };
                    *channel = if xor { kept ^ 0xFF } else { kept };
                }
                continue;
            }
            let source_at = shape_row * shape_pitch + shape_column * 4;
            let Some(source) = bits.get(source_at..source_at + 4) else {
                continue;
            };
            if shape.Type == COLOR {
                let alpha = u32::from(source[3]);
                for channel in 0..3 {
                    let blended = (u32::from(source[channel]) * alpha
                        + u32::from(pixel[channel]) * (255 - alpha))
                        / 255;
                    pixel[channel] = blended as u8;
                }
            } else if source[3] == 0 {
                // Masked color: alpha 0 replaces, 0xFF inverts by XOR.
                pixel[..3].copy_from_slice(&source[..3]);
            } else {
                for channel in 0..3 {
                    pixel[channel] ^= source[channel];
                }
            }
        }
    }
}

// -- Windows Graphics Capture of a window --

/// One window's capture.
pub(crate) struct WindowSource {
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    device: IDirect3DDevice,
    size: SizeInt32,
    last: Option<ID3D11Texture2D>,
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
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        // Windows 10 2004 and later; older ones show the pointer anyway.
        let _ = session.SetIsCursorCaptureEnabled(true);
        session.StartCapture()?;
        Ok(Self {
            _item: item,
            pool,
            session,
            device,
            size,
            last: None,
        })
    }

    /// Takes the newest captured frame, if one came.
    pub(crate) fn poll(&mut self, gpu: &Gpu) -> Result<Polled> {
        let mut newest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            newest = Some(frame);
        }
        let Some(frame) = newest else {
            return Ok(Polled::default());
        };
        let content = frame.ContentSize()?;
        // SAFETY: the frame's surface is a D3D11 texture of this device.
        let texture: ID3D11Texture2D = unsafe {
            frame
                .Surface()?
                .cast::<IDirect3DDxgiInterfaceAccess>()?
                .GetInterface()?
        };
        gpu.keep(&texture, &mut self.last)?;
        frame.Close()?;
        if content.Width != self.size.Width || content.Height != self.size.Height {
            // The window changed size: the pool follows it.
            self.size = content;
            self.pool.Recreate(
                &self.device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                content,
            )?;
        }
        Ok(Polled { fresh: true })
    }

    /// The last captured picture; `None` before the first.
    pub(crate) fn picture(&self) -> Option<ID3D11Texture2D> {
        self.last.clone()
    }
}

impl Drop for WindowSource {
    fn drop(&mut self) {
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

/// The video processor of one capture's output size.
pub(crate) struct Converter {
    width: u32,
    height: u32,
    output: ID3D11Texture2D,
    staging: ID3D11Texture2D,
    /// The processor for the input size it was made for.
    processor: Option<Processor>,
}

struct Processor {
    input: (u32, u32),
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    output_view: ID3D11VideoProcessorOutputView,
    /// The input view of the texture it was made for.
    input_view: Option<(ID3D11Texture2D, ID3D11VideoProcessorInputView)>,
}

/// RGB at full range in.
const RGB_FULL: D3D11_VIDEO_PROCESSOR_COLOR_SPACE =
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
/// BT.709 YCbCr at studio range (16-235) out: `YCbCr_Matrix` 1, `Nominal_Range` 1.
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
        Ok(Self {
            width,
            height,
            output: texture(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0)?,
            staging: texture(D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32)?,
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
                let mut output_view = None;
                gpu.video_device.CreateVideoProcessorOutputView(
                    &self.output,
                    &enumerator,
                    &desc,
                    Some(&mut output_view),
                )?;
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
                    output_view: output_view.ok_or_else(windows::core::Error::empty)?,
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
    /// rotated monitor's duplicated image), scales it into the output keeping
    /// its aspect, and converts it to NV12 on the GPU.
    pub(crate) fn convert(
        &mut self,
        gpu: &Gpu,
        texture: &ID3D11Texture2D,
        rect: Rect,
        rotation: Rotation,
    ) -> Result<()> {
        let size = texture_size(texture);
        let bounds = Rect::new(0, 0, size.0 as i32, size.1 as i32);
        let source = rect.clamped(bounds);
        if source.is_empty() {
            return Ok(());
        }
        let upright = if rotation.swaps_sides() {
            (source.height(), source.width())
        } else {
            (source.width(), source.height())
        };
        let destination = letterbox(upright, (self.width as i32, self.height as i32));
        let (width, height) = (self.width, self.height);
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
            return Ok(());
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
            context.VideoProcessorBlt(&processor.processor, &processor.output_view, 0, &streams)
        };
        let [stream] = streams;
        drop(std::mem::ManuallyDrop::into_inner(stream.pInputSurface));
        blitted
    }

    /// Reads the last converted picture into `into`.
    pub(crate) fn read(&self, gpu: &Gpu, into: &mut Nv12) -> Result<()> {
        let (width, height) = (self.width as usize, self.height as usize);
        into.width = self.width;
        into.height = self.height;
        into.data.resize(width * height * 3 / 2, 0);
        // SAFETY: copies between two NV12 textures of the same size; the
        // mapped memory is read only between Map and Unmap, within the
        // planes' rows.
        unsafe {
            gpu.context.CopyResource(&self.staging, &self.output);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let base = mapped.pData.cast::<u8>();
            for row in 0..height + height / 2 {
                let source = std::slice::from_raw_parts(base.add(row * pitch), width);
                into.data[row * width..(row + 1) * width].copy_from_slice(source);
            }
            gpu.context.Unmap(&self.staging, 0);
        }
        Ok(())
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
    fn a_color_pointer_blends_by_its_alpha() {
        let shape = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: 2,
            Width: 1,
            Height: 1,
            Pitch: 4,
            ..Default::default()
        };
        let mut pixels = [100, 100, 100, 255];
        blend_pointer(&mut pixels, 4, (0, 0), (1, 1), &shape, &[255, 0, 0, 255]);
        assert_eq!(&pixels[..3], &[255, 0, 0]);
        let mut pixels = [100, 100, 100, 255];
        blend_pointer(&mut pixels, 4, (0, 0), (1, 1), &shape, &[255, 0, 0, 0]);
        assert_eq!(&pixels[..3], &[100, 100, 100]);
    }

    #[test]
    fn a_monochrome_pointer_ands_then_xors() {
        // One row of 8 pixels: AND mask row, then XOR mask row.
        let shape = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: 1,
            Width: 8,
            Height: 2,
            Pitch: 1,
            ..Default::default()
        };
        // Pixel 0: AND 0, XOR 0 -> black. Pixel 1: AND 1, XOR 0 -> kept.
        // Pixel 2: AND 1, XOR 1 -> inverted.
        let bits = [0b0110_0000, 0b0010_0000];
        let mut pixels = [50_u8; 12];
        blend_pointer(&mut pixels, 12, (0, 0), (3, 1), &shape, &bits);
        assert_eq!(&pixels[0..3], &[0, 0, 0]);
        assert_eq!(&pixels[4..7], &[50, 50, 50]);
        assert_eq!(&pixels[8..11], &[205, 205, 205]);
    }
}
