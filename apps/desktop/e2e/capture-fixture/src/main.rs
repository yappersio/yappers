//! Share-capture measurement fixture (test-only, never shipped).
//!
//! One process opens one source window off every monitor -- never on the owner's screen, never
//! activated, no taskbar button -- that renders continuously, and counts once per second how
//! many frames the source made and how many the chosen capture delivered:
//!
//! - `--content d3d`: a D3D11 flip-model swap chain (`DXGI_SWAP_EFFECT_FLIP_DISCARD`), the way a
//!   modern game presents; `--interval 0` presents unthrottled, `1` on vsync.
//! - `--content gdi`: the window is painted with GDI once per DWM composition.
//! - `--target window`: Windows Graphics Capture of that window (what Chromium's window capture
//!   uses on Windows 10 1903 and later).
//! - `--target monitor`: DXGI Desktop Duplication of the primary monitor (what Chromium's screen
//!   capture uses by default). It draws no border, unlike a WGC monitor capture on Windows 10.
//! - `--target none`: no capture here; the first line names the source
//!   window's handle for the app's own capture to measure (`native_measure`).
//! - `--cover`: a topmost window, also off-screen, covers the source window.
//! - `--item-check`: only says whether the foreground window can be a WGC capture item (no
//!   capture starts), the control for the off-screen source window, which Windows 10 22H2
//!   refuses as an item (`E_INVALIDARG`, measured 2026-11-21).
//!
//! Every window belongs to this process and is destroyed before it exits; a killed process takes
//! them with it. Output: one JSON line per second on stdout.

#![cfg(windows)]

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use windows::{
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::{COLORREF, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
                ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
            },
            Dwm::DwmFlush,
            Dxgi::{
                Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                CreateDXGIFactory1, DXGI_OUTDUPL_FRAME_INFO, DXGI_PRESENT, DXGI_SCALING_STRETCH,
                DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD,
                DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice, IDXGIFactory2,
                IDXGIOutput1, IDXGIResource,
            },
            Gdi::{
                CreateSolidBrush, DeleteObject, FillRect, GetDC, HGDIOBJ, MONITOR_DEFAULTTOPRIMARY,
                MonitorFromPoint, ReleaseDC,
            },
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            WinRT::{
                Direct3D11::CreateDirect3D11DeviceFromDXGIDevice,
                Graphics::Capture::IGraphicsCaptureItemInterop, RO_INIT_MULTITHREADED,
                RoInitialize,
            },
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
            MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow,
            TranslateMessage, WINDOW_EX_STYLE, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOPMOST,
            WS_POPUP,
        },
    },
    core::{IInspectable, Interface, PCWSTR, Result, w},
};

/// The source window's rectangle, left of every monitor.
const SOURCE: RECT = RECT {
    left: -3000,
    top: 100,
    right: -1720,
    bottom: 820,
};

#[derive(Clone, Copy, PartialEq)]
enum Content {
    D3d,
    Gdi,
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Window,
    Monitor,
    /// No capture here: another process (the app's own capture) measures
    /// the source window, whose handle the first line names.
    None,
}

struct Options {
    content: Content,
    target: Target,
    cover: bool,
    seconds: u64,
    interval: u32,
    item_check: bool,
}

fn options() -> Options {
    let mut options = Options {
        content: Content::D3d,
        target: Target::Window,
        cover: false,
        seconds: 10,
        interval: 1,
        item_check: false,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut index = 0;
    while index < args.len() {
        let value = args.get(index + 1).map(String::as_str).unwrap_or_default();
        match args[index].as_str() {
            "--content" => {
                options.content = if value == "gdi" {
                    Content::Gdi
                } else {
                    Content::D3d
                };
                index += 1;
            }
            "--target" => {
                options.target = match value {
                    "monitor" => Target::Monitor,
                    "none" => Target::None,
                    _ => Target::Window,
                };
                index += 1;
            }
            "--seconds" => {
                options.seconds = value.parse().unwrap_or(10).clamp(1, 600);
                index += 1;
            }
            "--interval" => {
                options.interval = value.parse().unwrap_or(1).min(1);
                index += 1;
            }
            "--cover" => options.cover = true,
            "--item-check" => options.item_check = true,
            _ => {}
        }
        index += 1;
    }
    options
}

extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the default handling for a window this process created.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// An off-screen window that is never activated and has no taskbar button (`WS_EX_NOACTIVATE`
/// without `WS_EX_APPWINDOW`).
fn off_screen_window(rect: RECT, extra: WINDOW_EX_STYLE) -> Result<HWND> {
    // SAFETY: plain Win32 window creation on the calling thread; the class is registered once
    // per name (a second registration fails harmlessly).
    unsafe {
        let instance = GetModuleHandleW(PCWSTR::null())?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: w!("YappersCaptureFixture"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | extra,
            w!("YappersCaptureFixture"),
            w!("YappersCaptureFixture"),
            WS_POPUP,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Ok(hwnd)
    }
}

fn pump() {
    let mut message = MSG::default();
    // SAFETY: the calling thread's own message queue.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    // SAFETY: out-pointers to locals.
    unsafe {
        D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    Ok((device.expect("device"), context.expect("context")))
}

/// Renders into `hwnd` until `stop`, counting every frame in `made`.
fn render(
    content: Content,
    interval: u32,
    hwnd: HWND,
    stop: &AtomicBool,
    made: &AtomicU64,
) -> Result<()> {
    let width = (SOURCE.right - SOURCE.left) as u32;
    let height = (SOURCE.bottom - SOURCE.top) as u32;
    let mut frame = 0u32;
    match content {
        Content::D3d => {
            let (device, context) = device()?;
            // SAFETY: D3D11/DXGI calls on objects this thread owns.
            unsafe {
                let factory: IDXGIFactory2 = CreateDXGIFactory1()?;
                let desc = DXGI_SWAP_CHAIN_DESC1 {
                    Width: width,
                    Height: height,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    Scaling: DXGI_SCALING_STRETCH,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                    ..Default::default()
                };
                let swap_chain =
                    factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
                let buffer: ID3D11Texture2D = swap_chain.GetBuffer(0)?;
                let mut target: Option<ID3D11RenderTargetView> = None;
                device.CreateRenderTargetView(&buffer, None, Some(&mut target))?;
                let target = target.expect("render target");
                while !stop.load(Ordering::Relaxed) {
                    pump();
                    frame = frame.wrapping_add(1);
                    let shade = (frame % 255) as f32 / 255.0;
                    context.ClearRenderTargetView(&target, &[shade, 1.0 - shade, 0.5, 1.0]);
                    swap_chain.Present(interval, DXGI_PRESENT(0)).ok()?;
                    made.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        Content::Gdi => {
            let rect = RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            while !stop.load(Ordering::Relaxed) {
                pump();
                frame = frame.wrapping_add(1);
                let shade = frame % 255;
                // SAFETY: GDI calls on this thread's own window and objects.
                unsafe {
                    let dc = GetDC(Some(hwnd));
                    let brush =
                        CreateSolidBrush(COLORREF(shade | ((255 - shade) << 8) | (128 << 16)));
                    FillRect(dc, &rect, brush);
                    let _ = DeleteObject(HGDIOBJ(brush.0));
                    ReleaseDC(Some(hwnd), dc);
                    let _ = DwmFlush();
                }
                made.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    Ok(())
}

/// A thread with one window that lives until `stop`; `body` runs its loop.
fn window_thread(
    rect: RECT,
    extra: WINDOW_EX_STYLE,
    stop: Arc<AtomicBool>,
    body: impl FnOnce(HWND, &AtomicBool) + Send + 'static,
) -> (thread::JoinHandle<()>, HWND) {
    let (sender, receiver) = mpsc::channel();
    let handle = thread::spawn(move || {
        let hwnd = off_screen_window(rect, extra).expect("fixture window");
        sender.send(hwnd.0 as isize).expect("send window");
        body(hwnd, &stop);
        // SAFETY: the window this thread created.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    });
    let raw = receiver.recv().expect("window handle");
    (handle, HWND(raw as *mut _))
}

/// Counts what Windows Graphics Capture delivers of `hwnd`.
fn capture_window(hwnd: HWND, captured: Arc<AtomicU64>) -> Result<impl Drop> {
    let (device, _context) = device()?;
    let dxgi: IDXGIDevice = device.cast()?;
    // SAFETY: WinRT interop on a valid window and device.
    let (item, winrt_device): (GraphicsCaptureItem, IDirect3DDevice) = unsafe {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item = interop
            .CreateForWindow(hwnd)
            .inspect_err(|error| eprintln!("the source window is no capture item: {error}"))?;
        (item, CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?)
    };
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        item.Size()?,
    )?;
    pool.FrameArrived(
        &TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |pool, _| {
            if pool.ok().is_ok_and(|pool| pool.TryGetNextFrame().is_ok()) {
                captured.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        }),
    )?;
    let session = pool.CreateCaptureSession(&item)?;
    let _ = session.SetIsCursorCaptureEnabled(false);
    session.StartCapture()?;
    struct Running(
        windows::Graphics::Capture::GraphicsCaptureSession,
        Direct3D11CaptureFramePool,
    );
    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.Close();
            let _ = self.1.Close();
        }
    }
    Ok(Running(session, pool))
}

/// Counts the primary monitor's image updates with DXGI Desktop Duplication until `stop`.
fn capture_monitor(stop: Arc<AtomicBool>, captured: Arc<AtomicU64>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let run = || -> Result<()> {
            let (device, _context) = device()?;
            let dxgi: IDXGIDevice = device.cast()?;
            // SAFETY: DXGI calls on this thread's own device.
            unsafe {
                let adapter = dxgi.GetAdapter()?;
                let output: IDXGIOutput1 = adapter.EnumOutputs(0)?.cast()?;
                let duplication = output.DuplicateOutput(&device)?;
                while !stop.load(Ordering::Relaxed) {
                    let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                    let mut resource: Option<IDXGIResource> = None;
                    if duplication
                        .AcquireNextFrame(50, &mut info, &mut resource)
                        .is_ok()
                    {
                        if info.LastPresentTime != 0 {
                            captured.fetch_add(1, Ordering::Relaxed);
                        }
                        drop(resource);
                        duplication.ReleaseFrame()?;
                    }
                }
            }
            Ok(())
        };
        if let Err(error) = run() {
            eprintln!("monitor capture failed: {error}");
        }
    })
}

fn main() -> Result<()> {
    let options = options();
    if options.item_check {
        // Whether the foreground (on-screen) window can be a capture item. Only the item is made:
        // no capture starts, so no border is drawn and nothing is read.
        // SAFETY: WinRT interop on a window handle the system just returned.
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
            let interop =
                windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: Result<GraphicsCaptureItem> = interop.CreateForWindow(GetForegroundWindow());
            println!("{{\"foregroundItem\":{}}}", item.is_ok());
        }
        return Ok(());
    }
    // SAFETY: process entry, before any WinRT use.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let stop = Arc::new(AtomicBool::new(false));
    let made = Arc::new(AtomicU64::new(0));
    let captured = Arc::new(AtomicU64::new(0));

    let (content, interval) = (options.content, options.interval);
    let counter = made.clone();
    let (source_thread, hwnd) = window_thread(
        SOURCE,
        WINDOW_EX_STYLE(0),
        stop.clone(),
        move |hwnd, stop| {
            if let Err(error) = render(content, interval, hwnd, stop, &counter) {
                eprintln!("render failed: {error}");
            }
        },
    );
    let cover_thread = options.cover.then(|| {
        let rect = RECT {
            left: SOURCE.left - 20,
            top: SOURCE.top - 40,
            right: SOURCE.right + 20,
            bottom: SOURCE.bottom + 40,
        };
        window_thread(rect, WS_EX_TOPMOST, stop.clone(), |_, stop| {
            while !stop.load(Ordering::Relaxed) {
                pump();
                thread::sleep(Duration::from_millis(10));
            }
        })
        .0
    });

    // Let the source settle before counting.
    thread::sleep(Duration::from_millis(500));
    let (window_capture, monitor_thread) = match options.target {
        Target::Window => (Some(capture_window(hwnd, captured.clone())), None),
        Target::Monitor => (None, Some(capture_monitor(stop.clone(), captured.clone()))),
        Target::None => (None, None),
    };
    if let Some(Err(error)) = &window_capture {
        eprintln!("window capture failed: {error}");
    }
    // SAFETY: a point query; the handle is only printed.
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    println!(
        "{{\"content\":\"{}\",\"target\":\"{}\",\"cover\":{},\"interval\":{},\"monitor\":{},\"window\":{}}}",
        if options.content == Content::D3d {
            "d3d"
        } else {
            "gdi"
        },
        match options.target {
            Target::Window => "window",
            Target::Monitor => "monitor",
            Target::None => "none",
        },
        options.cover,
        options.interval,
        monitor.0 as isize,
        hwnd.0 as isize
    );
    let start = Instant::now();
    let (mut last_made, mut last_captured) = (
        made.load(Ordering::Relaxed),
        captured.load(Ordering::Relaxed),
    );
    for second in 1..=options.seconds {
        let due = start + Duration::from_secs(second);
        thread::sleep(due.saturating_duration_since(Instant::now()));
        let (now_made, now_captured) = (
            made.load(Ordering::Relaxed),
            captured.load(Ordering::Relaxed),
        );
        println!(
            "{{\"s\":{second},\"content\":{},\"captured\":{}}}",
            now_made - last_made,
            now_captured - last_captured
        );
        (last_made, last_captured) = (now_made, now_captured);
    }
    drop(window_capture);
    stop.store(true, Ordering::Relaxed);
    if let Some(handle) = monitor_thread {
        let _ = handle.join();
    }
    let _ = source_thread.join();
    if let Some(handle) = cover_thread {
        let _ = handle.join();
    }
    Ok(())
}
