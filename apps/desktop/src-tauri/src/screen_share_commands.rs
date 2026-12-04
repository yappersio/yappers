//! Screen sharing Tauri commands and events (T13, SS3). Each command forwards
//! straight to its `DesktopState` method; see `state/screen_share.rs` for the
//! rules, `state/screen_share/dto.rs` for the shapes and `frame.rs` there for
//! the binary frame message. `src/bridge/screenShareBridge.ts` is the
//! frontend's side.
//!
//! ## Commands
//!
//! - Settings and state: `screen_share_settings`, `screen_share_set_help_relay`,
//!   `screen_share_set_stream_volume`, `screen_share_state`,
//!   `screen_share_streamers`, and `screen_share_report_media_error` and
//!   `screen_share_report_stats` for the lifecycle log.
//! - Capture: `screen_share_arm_capture` before the page calls
//!   `getDisplayMedia`, `screen_share_disarm_capture` once that call settled.
//! - Sharing: `screen_share_start` names its track and takes a channel for the
//!   share's events; `screen_share_push_frames` takes a batch as a raw body,
//!   or as one base64 string in `frames` where the webview has no raw body
//!   (Android); `screen_share_update` and `screen_share_stop` name their
//!   track too. A share with sound captures the system's sound in Rust itself
//!   (`state/screen_share/sound.rs`).
//! - Watching: the page opens ONE frames channel with
//!   `screen_share_open_frames`; `screen_share_subscribe` adds a
//!   `(sharer, track)` subscription and answers its number;
//!   `screen_share_set_subscription`, `screen_share_request_keyframe`,
//!   `screen_share_subscription_status`, `screen_share_ack_frames`,
//!   `screen_share_unsubscribe` and `screen_share_unsubscribe_all` steer it.
//! - Drawing on a shared screen: a viewer asks with
//!   `screen_share_request_draw` and sends stroke batches with
//!   `screen_share_send_stroke`; the sharer answers with
//!   `screen_share_answer_draw` and takes it back with
//!   `screen_share_revoke_draw`. The sharer's overlay window is
//!   `screen_share_overlay.rs`.
//!   The channel carries `{ subscription, event }` JSON at once and raw frame
//!   batches shared by every subscription.
//!
//! ## Event
//!
//! `screen-share-changed` with the whole screen share state
//! ([`ScreenShareStateResponse`]) at every change: this device goes live or
//! stops, a viewer joins or leaves, this device starts or stops watching, a
//! peer of the call announces a stream or ends it. A share's and a watch's own
//! events ride their channels.
//!
//! ## The webview's capture
//!
//! [`install_capture_guard`] hooks the webview's screen capture into the
//! capture gate (`state/screen_share/capture.rs`). Windows: WebView2's
//! `ScreenCaptureStarting` event cancels a capture the page did not arm.
//! Linux: WebKitGTK's `permission-request` signal grants display capture only
//! to a page of the app that armed it, and turns `enable-media-stream` on,
//! which wry leaves off. macOS captures natively, in a later slice.

use std::sync::Arc;

use tauri::{
    AppHandle, Manager,
    ipc::{Channel, InvokeBody, InvokeResponseBody, Request},
};

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::commands::json_body_bytes;
#[cfg(desktop)]
use crate::screen_share_overlay::OverlayTargetInput;
#[cfg(desktop)]
use crate::state::ScreenShareControlStateResponse;
use crate::state::{
    CodecDto, ControlEventInput, DecoderQueueInput, EncoderReportInput, MediaErrorInput,
    MediaStatsInput, PushOutcomeDto, ScreenShareSettingsResponse, ScreenShareStartedResponse,
    ScreenShareStateResponse, ScreenShareStreamersResponse, ScreenShareSubscribedResponse,
    ShareSettingsInput, SharerEventDto, SharerSink, StreamPeerDto, StrokeInputDto,
    SubscriptionStatusDto, TrackDto, WatchWantInput,
};

pub(crate) const SCREEN_SHARE_CHANGED_EVENT: &str = "screen-share-changed";

#[tauri::command]
pub fn screen_share_settings(state: Active) -> ScreenShareSettingsResponse {
    state.screen_share_settings()
}

/// Forwards one page media error into the lifecycle log: a closed source and
/// short error tokens only, never the page's message text.
#[tauri::command]
pub fn screen_share_report_media_error(error: MediaErrorInput) -> Result<(), CommandError> {
    error.validate()?;
    error.log();
    Ok(())
}

#[tauri::command]
pub async fn screen_share_set_help_relay(
    enabled: bool,
    state: Active,
) -> Result<ScreenShareSettingsResponse, CommandError> {
    state
        .screen_share_set_help_relay(enabled)
        .await
        .map_err(Into::into)
}

/// Turns the built-in screen capture on or off (Windows, Settings > Voice).
#[cfg(target_os = "windows")]
#[tauri::command]
pub fn screen_share_set_native_capture(
    enabled: bool,
    state: Active,
) -> Result<ScreenShareSettingsResponse, CommandError> {
    state
        .screen_share_set_native_capture(enabled)
        .map_err(Into::into)
}

/// Keeps the stream volume, a gain of `0..=200` percent and a mute.
#[tauri::command]
pub fn screen_share_set_stream_volume(
    gain_percent: u16,
    muted: bool,
    state: Active,
) -> Result<ScreenShareSettingsResponse, CommandError> {
    state
        .screen_share_set_stream_volume(gain_percent, muted)
        .map_err(Into::into)
}

#[tauri::command]
pub fn screen_share_state(state: Active) -> ScreenShareStateResponse {
    state.screen_share_state()
}

#[tauri::command]
pub fn screen_share_streamers(
    space_id: String,
    channel_id: String,
    state: Active,
) -> Result<ScreenShareStreamersResponse, CommandError> {
    state
        .screen_share_streamers(space_id, channel_id)
        .map_err(Into::into)
}

#[tauri::command]
#[cfg_attr(target_os = "android", allow(dead_code))]
pub fn screen_share_arm_capture(state: Active) -> Result<(), CommandError> {
    state.screen_share_arm_capture().map_err(Into::into)
}

#[tauri::command]
#[cfg_attr(target_os = "android", allow(dead_code))]
pub fn screen_share_disarm_capture(state: Active) {
    state.screen_share_disarm_capture();
}

/// Goes live on `track`; `encoder` is what the page encodes on, for the log.
#[tauri::command]
pub async fn screen_share_start(
    track: TrackDto,
    settings: ShareSettingsInput,
    encoder: EncoderReportInput,
    events: Channel<SharerEventDto>,
    state: Active,
) -> Result<ScreenShareStartedResponse, CommandError> {
    encoder.log();
    let sink: SharerSink = Arc::new(move |event| events.send(event).is_ok());
    state
        .screen_share_start(track, settings, sink)
        .await
        .map_err(Into::into)
}

/// Takes one batch as the raw body of the invoke: a batch message
/// (`state/screen_share/frame.rs`), and answers with one outcome per record,
/// in order. It runs off the main thread (test 0.0.1 #47: a frame never waits
/// on the window, nor the window on a frame); the page pushes one batch at a
/// time, so frames still reach the share in the order they were pushed.
#[tauri::command(async)]
pub fn screen_share_push_frames(
    request: Request<'_>,
    state: Active,
) -> Result<Vec<PushOutcomeDto>, CommandError> {
    let bytes;
    let message: &[u8] = match request.body() {
        InvokeBody::Raw(bytes) => bytes,
        // Android's webview has no raw invoke body: the page's bytes arrive as one base64 string.
        InvokeBody::Json(value) => {
            bytes = json_body_bytes(value, "frames", crate::state::FRAME_BATCH_MAX_BYTES)
                .unwrap_or_default();
            &bytes
        }
    };
    state.screen_share_push_frames(message).map_err(Into::into)
}

#[tauri::command]
pub async fn screen_share_update(
    track: TrackDto,
    settings: ShareSettingsInput,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_update(track, settings)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn screen_share_stop(track: TrackDto, state: Active) -> Result<(), CommandError> {
    state.screen_share_stop(track).await.map_err(Into::into)
}

/// The page opens its one frames channel: every subscription's events and
/// frames ride it, as `{ subscription, event }` JSON and raw batches.
#[tauri::command]
pub async fn screen_share_open_frames(frames: Channel<InvokeResponseBody>, state: Active) {
    let sink = Arc::new(move |body: InvokeResponseBody| frames.send(body).is_ok());
    state.screen_share_open_frames(sink).await;
}

/// Subscribes to `sharer`'s `track`; `want` is the encoding and limits the
/// stage asks for. The answer carries the host-made subscription number.
#[tauri::command]
pub async fn screen_share_subscribe(
    sharer: StreamPeerDto,
    track: TrackDto,
    want: WatchWantInput,
    decoders: Vec<CodecDto>,
    h264_level: u8,
    state: Active,
) -> Result<ScreenShareSubscribedResponse, CommandError> {
    state
        .screen_share_subscribe(sharer, track, want, &decoders, h264_level)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn screen_share_set_subscription(
    subscription: u32,
    want: WatchWantInput,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_set_subscription(subscription, want)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn screen_share_request_keyframe(
    subscription: u32,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_request_keyframe(subscription)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn screen_share_subscription_status(
    subscription: u32,
    state: Active,
) -> Result<SubscriptionStatusDto, CommandError> {
    state
        .screen_share_subscription_status(subscription)
        .await
        .map_err(Into::into)
}

/// Acknowledges every batch up to `batch`; `queues` carries each
/// subscription's decoder numbers.
#[tauri::command]
pub fn screen_share_ack_frames(batch: u32, queues: Vec<DecoderQueueInput>, state: Active) {
    state.screen_share_ack_frames(batch, &queues);
}

#[tauri::command]
pub async fn screen_share_unsubscribe(
    subscription: u32,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_unsubscribe(subscription)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn screen_share_unsubscribe_all(state: Active) -> Result<(), CommandError> {
    state
        .screen_share_unsubscribe_all()
        .await
        .map_err(Into::into)
}

/// The sharer allows or declines `viewer`'s request to draw on its screen.
#[tauri::command]
pub async fn screen_share_answer_draw(
    viewer: StreamPeerDto,
    allow: bool,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_answer_draw(viewer, allow)
        .await
        .map_err(Into::into)
}

/// The sharer takes drawing back from `viewer`.
#[tauri::command]
pub async fn screen_share_revoke_draw(
    viewer: StreamPeerDto,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_revoke_draw(viewer)
        .await
        .map_err(Into::into)
}

/// Asks the sharer of the watched screen whether this device may draw.
#[tauri::command]
pub async fn screen_share_request_draw(
    subscription: u32,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_request_draw(subscription)
        .await
        .map_err(Into::into)
}

/// One batch of a stroke this device draws on the watched screen.
#[tauri::command]
pub fn screen_share_send_stroke(
    subscription: u32,
    stroke: StrokeInputDto,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_send_stroke(subscription, stroke)
        .map_err(Into::into)
}

/// The share's capture target: a monitor's real bounds go to the control
/// guard, a window or an unknown monitor refuses control.
#[cfg(desktop)]
#[tauri::command]
pub fn screen_share_control_prepare(
    target: OverlayTargetInput,
    app: AppHandle,
    state: Active,
) -> ScreenShareControlStateResponse {
    let monitor = crate::screen_share_overlay::control_monitor(target, &state, &app);
    state.screen_share_set_control_monitor(monitor);
    ScreenShareControlStateResponse::of(
        state.screen_share_control_availability(),
        monitor.is_some(),
    )
}

/// The sharer allows or declines `viewer`'s control request.
#[tauri::command]
pub async fn screen_share_answer_control(
    viewer: StreamPeerDto,
    allow: bool,
    allow_shortcuts: bool,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_answer_control(viewer, allow, allow_shortcuts)
        .await
        .map_err(Into::into)
}

/// The sharer takes control back from `viewer`.
#[tauri::command]
pub async fn screen_share_revoke_control(
    viewer: StreamPeerDto,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_revoke_control(viewer)
        .await
        .map_err(Into::into)
}

/// Stops control on every screen publication: the Stop pill.
#[tauri::command]
pub async fn screen_share_stop_control(state: Active) -> Result<(), CommandError> {
    state
        .screen_share_stop_control(hub_app::ControlEnd::Revoked)
        .await
        .map_err(Into::into)
}

/// Asks the sharer of the watched screen whether this device may control it.
#[tauri::command]
pub async fn screen_share_request_control(
    subscription: u32,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_request_control(subscription)
        .await
        .map_err(Into::into)
}

/// One batch of this device's input while it controls the watched screen.
#[tauri::command]
pub fn screen_share_send_control_input(
    subscription: u32,
    events: Vec<ControlEventInput>,
    state: Active,
) -> Result<(), CommandError> {
    let unusable = || {
        CommandError::from(crate::state::DesktopStateError::ScreenShare(
            crate::state::ScreenShareErrorKind::NotControlling,
        ))
    };
    if events.is_empty() || events.len() > hub_core::limits::CONTROL_BATCH_MAX_EVENTS {
        return Err(unusable());
    }
    let events = events
        .into_iter()
        .map(ControlEventInput::into_hub)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(unusable)?;
    state
        .screen_share_send_control_input(subscription, events)
        .map_err(Into::into)
}

/// This device gives control of the watched screen back.
#[tauri::command]
pub async fn screen_share_release_control(
    subscription: u32,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_release_control(subscription)
        .await
        .map_err(Into::into)
}

/// Writes one 10 s lifecycle line of numbers and closed words.
#[tauri::command]
pub fn screen_share_report_stats(
    stats: MediaStatsInput,
    _state: Active,
) -> Result<(), CommandError> {
    stats.validate()?;
    stats.log();
    Ok(())
}

/// Starts the task that turns screen share changes into the desktop's
/// `screen-share-changed` event (see the module doc), after handing hub-app
/// the relay settings; it ends once the subscription closed.
pub(crate) fn spawn_events(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    let mut changes = state.subscribe_screen_share();
    runtime.spawn("screen-share-events", async move {
        state.apply_screen_share_relay_settings().await;
        while changes.changed().await.is_ok() {
            let state_now = state.screen_share_state();
            // The overlay belongs to the screen publication: when the last one
            // ends, the host closes it even if the page cannot ask.
            #[cfg(desktop)]
            if !state_now.shares_screen() {
                crate::screen_share_overlay::close(&app);
            }
            crate::account_events::emit_account(
                &app,
                state.event_session_id(),
                SCREEN_SHARE_CHANGED_EVENT,
                &state_now,
            );
        }
    });
}

/// Hooks the webview's screen capture into the capture gate (see the module
/// doc), on the platforms whose webview captures.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) fn install_capture_guard(app: &AppHandle) {
    if crate::account_host::current(app.app_handle()).is_none() {
        return;
    }
    install_platform_guard(app);
}

/// Whether the account open at the moment of the capture armed its gate. The hook is
/// installed once, so it must resolve the current account's gate on every event: a handler
/// that kept the first account's gate would cancel B's capture after a swap.
#[cfg(any(target_os = "windows", target_os = "linux", test))]
fn capture_allowed(
    state: Option<Arc<crate::state::DesktopState>>,
    now: std::time::Instant,
) -> bool {
    state.is_some_and(|state| state.screen_share_capture_gate().take(now))
}

/// The webviews that capture natively, or not at all, have no hook.
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
#[cfg_attr(target_os = "android", allow(dead_code))]
fn install_platform_guard(_app: &AppHandle) {}

/// WebView2 raises `ScreenCaptureStarting` before its picker: a capture the
/// gate does not allow is cancelled there.
#[cfg(target_os = "windows")]
fn install_platform_guard(app: &AppHandle) {
    use std::time::Instant;

    use webview2_com::{
        Microsoft::Web::WebView2::Win32::ICoreWebView2_27, ScreenCaptureStartingEventHandler,
    };
    use windows_core::Interface;

    use crate::window_lifecycle::MAIN_WINDOW_LABEL;

    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };
    let app = app.clone();
    let _ = window.with_webview(move |webview| {
        // SAFETY: WebView2 COM calls on the controller Tauri hands to this
        // closure, on the thread that owns it. The handler is a COM object
        // WebView2 holds a reference to; it resolves the current gate.
        unsafe {
            let Ok(core) = webview.controller().CoreWebView2() else {
                return;
            };
            // Older WebView2 runtimes lack the event: capture stays off.
            let Ok(core) = core.cast::<ICoreWebView2_27>() else {
                return;
            };
            let handler_app = app.clone();
            let handler = ScreenCaptureStartingEventHandler::create(Box::new(move |_, args| {
                if !capture_allowed(crate::account_host::current(&handler_app), Instant::now())
                    && let Some(args) = args
                {
                    let _ = args.SetCancel(true);
                }
                Ok(())
            }));
            let mut token = 0_i64;
            if core.add_ScreenCaptureStarting(&handler, &mut token).is_ok()
                && let Some(state) = crate::account_host::current(&app)
            {
                state.screen_share_capture_gate().guard_installed();
            }
        }
    });
}

/// Which WebKitGTK view asks for media: the app's main view, or any other
/// (a mini app's view never has this handler; it keeps WebKitGTK's own deny).
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MediaView {
    Main,
    // The handler is connected to the main view only; the decision still
    // names the other views so its tests can show they are denied.
    #[cfg_attr(not(test), allow(dead_code))]
    Other,
}

/// What a WebKitGTK user-media request asks for.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug, Default)]
struct MediaAsk {
    /// A screen or window (`getDisplayMedia`).
    display: bool,
    /// A camera, or a virtual one such as OBS Virtual Camera.
    video: bool,
    /// A microphone.
    audio: bool,
}

/// Whether a user-media request is allowed: only from the main view showing
/// the app's own page. A screen capture also needs the gate armed by a click
/// (`display_armed`, asked only for a screen, since asking takes the arm); a
/// camera or a microphone needs no arm, as on the other desktops. Everything
/// else is denied.
#[cfg(any(target_os = "linux", test))]
fn media_request_allowed(
    view: MediaView,
    own_page: bool,
    ask: MediaAsk,
    display_armed: impl FnOnce() -> bool,
) -> bool {
    if view != MediaView::Main || !own_page {
        return false;
    }
    if ask.display {
        return display_armed();
    }
    ask.video || ask.audio
}

/// WebKitGTK asks the host before it opens a screen, a camera or a
/// microphone: only the app's own page in the main view may, a screen only
/// for a capture the gate allows. The `enable-media-stream` setting, off in
/// wry, turns media on at all for this view.
#[cfg(target_os = "linux")]
fn install_platform_guard(app: &AppHandle) {
    use std::time::Instant;

    use webkit2gtk::{
        PermissionRequestExt, SettingsExt, UserMediaPermissionRequest, WebViewExt,
        glib::prelude::{Cast, ObjectExt},
    };

    use crate::state::CaptureGate;
    use crate::window_lifecycle::MAIN_WINDOW_LABEL;

    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };
    let app = app.clone();
    let _ = window.with_webview(move |webview| {
        let webview = webview.inner();
        if let Some(settings) = webview.settings() {
            settings.set_enable_media_stream(true);
        }
        let request_app = app.clone();
        webview.connect_permission_request(move |webview, request| {
            // Other permission kinds keep WebKitGTK's own handling.
            let Some(media) = request.downcast_ref::<UserMediaPermissionRequest>() else {
                return false;
            };
            let flag =
                |name: &str| media.find_property(name).is_some() && media.property::<bool>(name);
            let ask = MediaAsk {
                display: flag("is-for-display-device"),
                video: flag("is-for-video-device"),
                audio: flag("is-for-audio-device"),
            };
            let own_page = webview
                .uri()
                .is_some_and(|uri| CaptureGate::allows_page(uri.as_str()));
            let allowed = media_request_allowed(MediaView::Main, own_page, ask, || {
                capture_allowed(crate::account_host::current(&request_app), Instant::now())
            });
            if allowed {
                request.allow();
            } else {
                request.deny();
            }
            true
        });
        if let Some(state) = crate::account_host::current(&app) {
            state.screen_share_capture_gate().guard_installed();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAMERA: MediaAsk = MediaAsk {
        display: false,
        video: true,
        audio: false,
    };

    #[test]
    fn the_main_view_on_the_apps_own_page_may_open_a_camera_or_a_microphone() {
        assert!(media_request_allowed(MediaView::Main, true, CAMERA, || {
            false
        }));
        let microphone = MediaAsk {
            audio: true,
            ..MediaAsk::default()
        };
        assert!(media_request_allowed(
            MediaView::Main,
            true,
            microphone,
            || false
        ));
    }

    #[test]
    fn a_mini_app_view_or_a_foreign_page_opens_no_media() {
        assert!(!media_request_allowed(
            MediaView::Other,
            true,
            CAMERA,
            || true
        ));
        assert!(!media_request_allowed(
            MediaView::Main,
            false,
            CAMERA,
            || true
        ));
        let screen = MediaAsk {
            display: true,
            ..MediaAsk::default()
        };
        assert!(!media_request_allowed(
            MediaView::Other,
            true,
            screen,
            || true
        ));
        assert!(!media_request_allowed(
            MediaView::Main,
            false,
            screen,
            || true
        ));
        assert!(!media_request_allowed(
            MediaView::Main,
            true,
            MediaAsk::default(),
            || true
        ));
    }

    #[test]
    fn a_screen_needs_the_armed_gate_and_only_a_screen_takes_the_arm() {
        let screen = MediaAsk {
            display: true,
            ..MediaAsk::default()
        };
        assert!(media_request_allowed(MediaView::Main, true, screen, || {
            true
        }));
        assert!(!media_request_allowed(
            MediaView::Main,
            true,
            screen,
            || false
        ));
        let asked = std::cell::Cell::new(false);
        media_request_allowed(MediaView::Main, true, CAMERA, || {
            asked.set(true);
            true
        });
        assert!(!asked.get());
    }

    #[test]
    fn a_json_base64_frame_reads_as_its_bytes_and_anything_else_as_none() {
        let max = hub_core::limits::VIDEO_FRAME_MAX_BYTES + 1024;
        let encoded = data_encoding::BASE64.encode(&[1, 2, 255]);
        assert_eq!(
            json_body_bytes(&serde_json::json!({ "frame": encoded }), "frame", max),
            Some(vec![1, 2, 255])
        );
        assert_eq!(
            json_body_bytes(&serde_json::json!({ "piece": encoded }), "frame", max),
            None
        );
        assert_eq!(
            json_body_bytes(&serde_json::json!({ "frame": [1] }), "frame", max),
            None
        );
    }

    #[test]
    fn the_screen_share_event_has_a_stable_name() {
        assert_eq!(SCREEN_SHARE_CHANGED_EVENT, "screen-share-changed");
    }

    /// Finding 3: the hook resolves the account that is open when the capture starts, so B's
    /// arming lets B capture after a swap while A's unarmed gate does not.
    #[test]
    fn a_capture_uses_the_gate_of_the_account_open_at_that_moment() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let first_state = Arc::new(crate::state::DesktopState::open(Some(first.path())).unwrap());
        let second_state = Arc::new(crate::state::DesktopState::open(Some(second.path())).unwrap());
        let now = std::time::Instant::now();
        second_state.screen_share_capture_gate().arm(now);
        assert!(
            capture_allowed(Some(Arc::clone(&second_state)), now),
            "the armed account's gate lets its capture through"
        );
        assert!(
            !capture_allowed(Some(Arc::clone(&first_state)), now),
            "the old account's unarmed gate does not"
        );
        drop((first_state, second_state));
    }
}
