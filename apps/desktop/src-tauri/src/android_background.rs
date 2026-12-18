//! Android's native side for what runs without the webview: the background notifications (#3),
//! the lock-screen call screen (`LockedCallActivity.kt`, security review F1) and the biometric
//! unlock of the app lock (`AndroidBiometricEngine.kt`), all through the `AndroidBackgroundPlugin`
//! Kotlin plugin. Warm posts and dismissals use the open account's ordered delivery queue.
//! Biometric calls wait for the user's answer on the blocking pool. The data
//! key of a biometric unlock moves only between Rust and that native side, never the webview.

use std::sync::{
    Arc, Mutex, OnceLock, PoisonError, Weak,
    atomic::{AtomicU64, Ordering},
};

use hub_app::HubApp;
use hub_core::{ids::AccountId, sync::LockExt};
use hub_store::RoomScopedReadMarkerPosition;
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{
    Manager, Runtime,
    plugin::{Builder, TauriPlugin},
    tao::platform::android::prelude::{
        JNIEnv, JObject,
        jni::objects::{JString, JValue},
    },
};
use zeroize::Zeroizing;

use crate::background_notify::{
    AndroidNoticeChannel, AndroidNoticeQueue, BackgroundStay, ChannelRead, Notice, NoticeScope,
    PendingRetry, WarmContent, WarmPost,
};
use crate::command_error::CommandError;
use crate::lock_settings_commands::BiometricPromptCopy;
use crate::state::{DesktopState, encode_id, parse_account_id};

type Call = Box<dyn Fn(&'static str, Value) -> Result<Value, String> + Send + Sync>;
/// Answers the native plugin, waiting for it: run on the blocking pool.
static NATIVE: OnceLock<Call> = OnceLock::new();

/// What the lock-screen call screen asks of a DM call; Rust acts only on that exact call, as the
/// device that owns it.
#[derive(Clone, Copy, Debug)]
enum CallAction {
    Accept(bool),
    Decline,
    HangUp,
    Mute(bool),
}
type Act = Box<dyn Fn(String, CallAction) + Send + Sync>;
static ACT: OnceLock<Act> = OnceLock::new();

pub(crate) fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("android-background")
        .setup(|app, api| {
            let app = app.clone();
            let _ = ACT.set(Box::new(move |call_id, action| {
                let app = app.clone();
                crate::crash_capture::spawn_logged(async move {
                    let Some(state) = crate::account_host::current(app.app_handle()) else {
                        refuse_answer(&call_id, action);
                        return;
                    };
                    let result = match action {
                        CallAction::Accept(video) => {
                            let result = state.dm_call_accept_ringing(&call_id, video).await;
                            answer_result(&call_id, result.is_ok());
                            result
                        }
                        CallAction::Decline => state.dm_call_decline_ringing(&call_id).await,
                        CallAction::HangUp => state.dm_call_hang_up_own(&call_id).await,
                        CallAction::Mute(muted) => state.dm_call_mute_own(&call_id, muted).await,
                    };
                    if let Err(error) = result {
                        tracing::warn!(?error, ?action, "a lock-screen call action failed");
                    }
                });
            }));
            let native =
                api.register_android_plugin("io.yappers.app", "AndroidBackgroundPlugin")?;
            let call: Call = Box::new(move |command, args| {
                native
                    .run_mobile_plugin::<Value>(command, args)
                    .map_err(|error| error.to_string())
            });
            NATIVE
                .set(call)
                .map_err(|_| std::io::Error::other("Android background already registered"))?;
            Ok(())
        })
        .build()
}

fn call(command: &'static str, args: Value) -> Result<Value, String> {
    NATIVE
        .get()
        .ok_or_else(|| "not registered".to_owned())
        .and_then(|native| native(command, args))
}

fn send(command: &'static str, args: impl Serialize) {
    let Ok(args) = serde_json::to_value(args) else {
        return;
    };
    crate::crash_capture::spawn_blocking_logged(move || {
        if let Err(error) = call(command, args) {
            tracing::warn!(%error, command, "a native background call failed");
        }
    });
}

struct AndroidNoticeLane {
    session: u64,
    state: Weak<DesktopState>,
    queue: Arc<AndroidNoticeQueue>,
    current: Mutex<Option<(u64, WarmPost)>>,
}

static NOTICES: Mutex<Option<Arc<AndroidNoticeLane>>> = Mutex::new(None);

pub(crate) fn start_notice_session(state: &Arc<DesktopState>) {
    *NOTICES.lock_unpoisoned() = Some(Arc::new(AndroidNoticeLane {
        session: state.event_session_id(),
        state: Arc::downgrade(state),
        queue: Arc::new(AndroidNoticeQueue::default()),
        current: Mutex::new(None),
    }));
}

pub(crate) fn forget_displayed() {
    if let Some(lane) = NOTICES.lock_unpoisoned().as_ref() {
        lane.queue.forget_displayed();
    }
}

pub(crate) fn forget_notice_session() {
    NOTICES.lock_unpoisoned().take();
}

fn notice_lane(session: u64) -> Option<Arc<AndroidNoticeLane>> {
    NOTICES
        .lock_unpoisoned()
        .as_ref()
        .filter(|lane| lane.session == session)
        .cloned()
}

impl AndroidNoticeLane {
    fn state(&self, account: AccountId) -> Option<Arc<DesktopState>> {
        notice_lane(self.session)?;
        let state = self.state.upgrade()?;
        state.background_notice_identity(account)?;
        Some(state)
    }

    fn submit(self: &Arc<Self>, work: impl FnOnce(&Self) + Send + 'static) {
        let lane = Arc::clone(self);
        self.queue.submit(
            move || work(&lane),
            crate::crash_capture::spawn_blocking_logged,
        );
    }
}

fn channel_marker(
    state: &DesktopState,
    account: AccountId,
    channel: AndroidNoticeChannel,
) -> Option<Option<RoomScopedReadMarkerPosition>> {
    // The channel page already admitted the message. Display needs only a point
    // read of the current durable marker, never a page read or device unlock.
    state
        .app()
        .store()
        .room_scoped_read_marker(account, channel.room, channel.channel)
        .ok()
}

#[derive(Clone)]
pub(crate) struct NoticeGeneration {
    pub stay: Arc<BackgroundStay>,
    work: Option<(NoticeScope, bool)>,
    session: u64,
    generation: u64,
}

pub(crate) fn notice_generation(
    state: &DesktopState,
    stay: &Arc<BackgroundStay>,
) -> Option<NoticeGeneration> {
    let lane = notice_lane(state.event_session_id())?;
    Some(NoticeGeneration {
        work: None,
        stay: Arc::clone(stay),
        session: lane.session,
        generation: lane.queue.generation()?,
    })
}

pub(crate) fn generation_for_work(
    state: &DesktopState,
    stay: &Arc<BackgroundStay>,
    work: NoticeScope,
    retry: bool,
) -> Option<NoticeGeneration> {
    let lane = notice_lane(state.event_session_id())?;
    let Some(mut generation) = notice_generation(state, stay) else {
        // An invalidation can arrive while a password prompt is open. Register
        // before the second check so the completing change cannot miss it.
        stay.rejected(PendingRetry::Changed(work), true);
        if lane.queue.generation().is_some() {
            stay.retry_on_change();
        }
        return None;
    };
    generation.work = Some((work, retry));
    Some(generation)
}

pub(crate) struct NoticePrivacyChange {
    lane: Arc<AndroidNoticeLane>,
}

pub(crate) fn begin_notice_privacy_change(state: &DesktopState) -> Option<NoticePrivacyChange> {
    let lane = notice_lane(state.event_session_id())?;
    lane.queue.begin_privacy_change();
    Some(NoticePrivacyChange { lane })
}

impl NoticePrivacyChange {
    pub(crate) fn finish(self, clear: bool) {
        if clear {
            // Recovery or revocation can make new displays ineligible, but
            // neither can withdraw the obligation to remove old previews.
            self.lane.submit(|lane| {
                lane.queue.privacy_clear(|| {
                    if deliver_notice("dismissConversation", json!({"tag":"warm:privacy-clear"}))
                        .is_none()
                    {
                        crate::push_commands::clear_delivered_notifications();
                    }
                });
            });
        }
    }
}

impl Drop for NoticePrivacyChange {
    fn drop(&mut self) {
        self.lane.queue.end_privacy_change();
        if self.lane.queue.generation().is_some()
            && let Some(stay) = crate::background_notify::background_stay()
        {
            stay.retry_on_change();
        }
    }
}

fn deliver_notice(command: &'static str, args: Value) -> Option<Value> {
    match call(command, args) {
        Ok(answer) => Some(answer),
        Err(error) => {
            tracing::warn!(%error, command, "a native background call failed");
            None
        }
    }
}

async fn wait(command: &'static str, args: Value) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || call(command, args))
        .await
        .map_err(|error| error.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NoticeArgs<'a> {
    account_id: &'a str,
    title: &'a str,
    body: &'a str,
    target: Option<&'a str>,
    call_id: Option<&'a str>,
    /// The caller's name for the answered lock-screen call's title; none when names are hidden.
    caller_name: Option<&'a str>,
    video: bool,
    video_title_hidden: &'a str,
}

pub(crate) fn notify(account_id: &str, generation: NoticeGeneration, content: WarmContent) {
    let (Ok(account), Some(lane)) = (
        parse_account_id(account_id),
        notice_lane(generation.session),
    ) else {
        return;
    };
    lane.submit(move |lane| {
        let post = WarmPost {
            generation: generation.generation,
            stay: generation.stay.clone(),
            content,
        };
        let shown = lane.deliver(account, post);
        if let Some((scope, retry)) = generation.work {
            let scope = PendingRetry::Changed(scope);
            if shown {
                generation.stay.confirmed(scope);
            } else {
                // Drop the ticket (and pending IDs) before re-reading. One
                // immediate retry, then wait for a real change in eligibility.
                let unchanged = lane.queue.generation() == Some(generation.generation);
                generation.stay.rejected(scope, retry && unchanged);
            }
        }
    });
}

impl AndroidNoticeLane {
    fn deliver(&self, account: AccountId, post: WarmPost) -> bool {
        let Some(state) = self.state(account) else {
            return false;
        };
        if !post.preflight(|channel| channel_marker(&state, account, channel)) {
            return false;
        }
        // There is only one outstanding plugin invocation per account. A late
        // callback must never consume the next invocation's message.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        *self.current.lock_unpoisoned() = Some((ticket, post));
        let result = deliver_notice(
            "notify",
            json!({
                "accountId": encode_id(account.as_bytes()), "target": ticket.to_string()
            }),
        );
        // A resumed/closed activity may never have requested the payload.
        self.current.lock_unpoisoned().take();
        result.is_some_and(|reply| reply.get("shown").and_then(Value::as_bool) == Some(true))
    }
}

pub(crate) fn ring(
    account_id: &str,
    call_id: &str,
    notice: &Notice,
    caller_name: Option<&str>,
    video: bool,
    video_title_hidden: &str,
) {
    send(
        "ring",
        NoticeArgs {
            account_id,
            title: &notice.title,
            body: &notice.body,
            target: notice.target.as_deref(),
            call_id: Some(call_id),
            caller_name,
            video: video && !notice.title.is_empty(),
            video_title_hidden,
        },
    );
}

/// Removes `account_id`'s notices of the conversation `tag` names: it was read here or on a
/// sibling device (owner decision 2026-11-21).
pub(crate) fn dismiss_conversation(account_id: &str, tag: &str) {
    submit_read(account_id, tag, None);
}

pub(crate) fn retry_read(
    account: AccountId,
    channel: AndroidNoticeChannel,
    stay: &Arc<BackgroundStay>,
) {
    submit_read(
        &encode_id(account.as_bytes()),
        &channel.tag(),
        Some(stay.clone()),
    );
}

fn submit_read(account_id: &str, tag: &str, retry: Option<Arc<BackgroundStay>>) {
    let Ok(account) = parse_account_id(account_id) else {
        return;
    };
    let args = json!({ "accountId": account_id, "tag": tag });
    let Some(lane) = NOTICES.lock_unpoisoned().clone() else {
        send("dismissConversation", args);
        return;
    };
    let channel = AndroidNoticeChannel::from_tag(tag);
    lane.submit(move |lane| {
        let stay = crate::background_notify::background_stay();
        if let Some(expected) = &retry
            && !stay
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(expected, current))
        {
            return;
        }
        // Only a replacement needs a Ready account. Dismissals are already
        // scoped by the account and tag in Android's private receipts.
        if let Some(channel) = channel
            && let Some(state) = lane.state(account)
        {
            // This queue runs in spawn_blocking. Keep the page read off
            // Android's UI thread and ordered with posts and privacy clears.
            let decision =
                match channel_marker(&state, account, channel) {
                    Some(through) => tokio::runtime::Handle::current().block_on(
                        lane.queue
                            .after_read(&state, account, channel, through, stay.as_ref()),
                    ),
                    None => ChannelRead::Dismiss,
                };
            match decision {
                ChannelRead::Keep => return,
                ChannelRead::Replace(post) => {
                    let work = PendingRetry::Read(account, channel);
                    let current = post.stay.clone();
                    if lane.deliver(account, post) {
                        current.confirmed(work);
                    } else {
                        // Remove stale text immediately, but retain the coverage
                        // until a replacement, a complete read or a privacy clear.
                        deliver_notice("dismissConversation", args);
                        current.rejected(work, retry.is_some());
                    }
                    return;
                }
                ChannelRead::Dismiss => {}
            }
        }
        if deliver_notice("dismissConversation", args).is_some()
            && let Some(channel) = channel
        {
            lane.queue.dismissed(channel);
        }
    });
}

/// Android calls once, on the UI thread. Receipt creation and notify() both
/// happen inside the synchronous callback, after validation by Rust.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidNotificationEngine_nativeDisplayWarmNotice(
    mut env: JNIEnv<'_>,
    _: JObject<'_>,
    account_id: JString<'_>,
    ticket: JString<'_>,
    display: JObject<'_>,
) -> tauri::tao::platform::android::prelude::jni::sys::jboolean {
    let Ok(account) = env.get_string(&account_id).map(String::from) else {
        return 0;
    };
    let Ok(ticket) = env.get_string(&ticket).map(String::from) else {
        return 0;
    };
    let (Ok(account), Ok(ticket)) = (parse_account_id(&account), ticket.parse::<u64>()) else {
        return 0;
    };
    let Some(lane) = NOTICES.lock_unpoisoned().clone() else {
        return 0;
    };
    let Some(state) = lane.state(account) else {
        return 0;
    };
    let Some((_, post)) = lane
        .current
        .lock_unpoisoned()
        .take_if(|(id, _)| *id == ticket)
    else {
        return 0;
    };
    u8::from(post.display(
        &lane.queue,
        &state,
        |channel| channel_marker(&state, account, channel),
        |notice, tag| {
            let mut payload = crate::background_notify::warm_payload(notice, tag);
            if post.chat_locked() {
                payload["chatLocked"] = Value::Bool(true);
            }
            if post.replacement() {
                payload["replacement"] = Value::Bool(true);
            }
            let result = env.new_string(payload.to_string()).and_then(|payload| {
                env.call_method(
                    &display,
                    "test",
                    "(Ljava/lang/Object;)Z",
                    &[JValue::Object(&payload)],
                )?
                .z()
            });
            result.unwrap_or_else(|_| {
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_clear();
                }
                tracing::warn!("a native warm notice failed to display");
                false
            })
        },
    ))
}

pub(crate) fn cancel_ring(call_id: String) {
    send("cancelRing", json!({ "callId": call_id }));
}

/// H4: relaunches the app's activity in a new process, then ends this one: a wipe or a Start
/// fresh restarts for real on Android, as the desktop's restart does. Answers whether the native
/// side took it; on `false` the caller exits as before.
pub(crate) fn relaunch() -> bool {
    call("relaunch", json!({})).is_ok()
}

/// L10: with the app lock on, the window is secure: no screenshots, no content in recents.
pub(crate) fn secure_window(secure: bool) {
    send("secureWindow", json!({ "secure": secure }));
}

/// The DM call `call_id` is over: an answered lock-screen call screen closes.
pub(crate) fn call_ended(call_id: String) {
    send("callEnded", json!({ "callId": call_id }));
}

/// Mirrors the Lock setting the call screen reads when a ring starts (Rust holds the truth).
pub(crate) fn mirror_calls_require_unlock(enabled: bool) {
    send("lockCalls", json!({ "requireUnlock": enabled }));
}

// -- The background file transfer --

/// The app whose transfers the `dataSync` service's daily limit pauses; replaced when the
/// state reopens. Held weakly: a swap that drops the account drops its app and closes its
/// store (desktop-host-2 M2).
static TRANSFER_APP: Mutex<Weak<HubApp>> = Mutex::new(Weak::new());

/// Installs the `dataSync` foreground-service hook; called when the desktop state opens on
/// Android. It is the same transfer assertion the iOS background task uses.
pub(crate) fn install_transfer_assertion(app: &Arc<HubApp>) {
    *TRANSFER_APP.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(app);
    app.set_attachment_transfer_assertion(|running, count| {
        let notice = crate::background_notify::transfer_notice(count);
        let (channel, title, body) = notice.map_or_else(
            || (String::new(), String::new(), String::new()),
            |notice| (notice.channel, notice.title, notice.body),
        );
        send(
            "transfers",
            TransferArgs {
                active: running,
                title: &title,
                body: &body,
                channel: &channel,
            },
        );
    });
}

#[derive(Serialize)]
struct TransferArgs<'a> {
    active: bool,
    title: &'a str,
    body: &'a str,
    channel: &'a str,
}

/// The app is leaving: no transfer needs the service.
pub(crate) fn stop_transfer_service() {
    send(
        "transfers",
        TransferArgs {
            active: false,
            title: "",
            body: "",
            channel: "",
        },
    );
}

/// Android's `dataSync` daily limit ran out (`AndroidTransferService.onTimeout`): pause the
/// transfers now; their retry book keeps every wait due and the app's resume re-arms them.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_AndroidTransferService_nativeTransferTimeout(
    _env: JNIEnv<'_>,
    _: JObject<'_>,
) {
    let app = TRANSFER_APP
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .upgrade();
    if let Some(app) = app {
        app.pause_attachment_transfers();
    }
}

// -- The biometric unlock --

pub(crate) enum Unwrapped {
    Key {
        key: Zeroizing<[u8; 32]>,
        failures: u8,
    },
    Refused {
        failures: u8,
        code: &'static str,
    },
}

pub(crate) fn biometric_available() -> bool {
    call("biometricStatus", json!({}))
        .ok()
        .and_then(|value| value["available"].as_bool())
        .unwrap_or(false)
}

/// #173: whether the phone can show its biometric or device-credential presence prompt.
pub(crate) fn presence_available() -> bool {
    call("presenceStatus", json!({}))
        .ok()
        .and_then(|value| value["available"].as_bool())
        .unwrap_or(false)
}

/// #173: one fresh presence prompt; no key and no app input names its result.
pub(crate) async fn presence_prompt(reason: &str) -> crate::presence::Presence {
    let Ok(value) = wait("presencePrompt", json!({ "reason": reason })).await else {
        return crate::presence::Presence::Cancelled;
    };
    if value["verified"].as_bool() == Some(true) {
        crate::presence::Presence::Verified
    } else {
        match value["error"].as_str() {
            Some("unavailable") => crate::presence::Presence::Unavailable,
            _ => crate::presence::Presence::Cancelled,
        }
    }
}

pub(crate) fn biometric_delete(alias: String) {
    send("biometricDelete", json!({ "alias": alias }));
}

fn hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

fn unhex(value: &Value) -> Option<Vec<u8>> {
    data_encoding::HEXLOWER
        .decode(value.as_str()?.as_bytes())
        .ok()
}

/// The platform's refusal codes, as the webview's copy knows them.
fn refusal(code: &str) -> &'static str {
    match code {
        "cancelled" => "biometric_cancelled",
        "lockout" => "biometric_lockout",
        "invalidated" => "biometric_invalidated",
        "unavailable" => "biometric_unavailable",
        _ => "biometric_failed",
    }
}

/// Wraps `dek` under a new biometric-bound platform key, after one biometric check.
pub(crate) async fn biometric_wrap(
    alias: String,
    aad: [u8; 32],
    dek: Zeroizing<[u8; 32]>,
    copy: BiometricPromptCopy,
) -> Result<hub_app::BiometricWrap, CommandError> {
    let args = json!({ "alias": alias, "aad": hex(&aad), "dek": hex(&dek[..]), "copy": copy });
    drop(dek);
    let value = wait("biometricWrap", args)
        .await
        .map_err(|_| CommandError::from_code("biometric_failed"))?;
    if let Some(code) = value["error"].as_str() {
        return Err(CommandError::from_code(refusal(code)));
    }
    let nonce = unhex(&value["nonce"]).and_then(|nonce| <[u8; 12]>::try_from(nonce).ok());
    let ciphertext = unhex(&value["ciphertext"]).filter(|bytes| bytes.len() == 48);
    match (nonce, ciphertext) {
        (Some(nonce), Some(ciphertext)) => Ok(hub_app::BiometricWrap { nonce, ciphertext }),
        _ => Err(CommandError::from_code("biometric_failed")),
    }
}

/// Unwraps the data key after a biometric check; failed touches are counted either way.
pub(crate) async fn biometric_unwrap(
    alias: String,
    material: hub_app::BiometricMaterial,
    copy: BiometricPromptCopy,
) -> Unwrapped {
    let args = json!({
        "alias": alias,
        "aad": hex(&material.aad),
        "nonce": hex(&material.wrap.nonce),
        "ciphertext": hex(&material.wrap.ciphertext),
        "copy": copy,
    });
    let Ok(value) = wait("biometricUnwrap", args).await else {
        return Unwrapped::Refused {
            failures: 0,
            code: "biometric_failed",
        };
    };
    let failures = value["failures"].as_u64().map_or(0, |count| {
        count.min(u64::from(hub_app::MAX_BIOMETRIC_FAILURES)) as u8
    });
    if let Some(code) = value["error"].as_str() {
        return Unwrapped::Refused {
            failures,
            code: refusal(code),
        };
    }
    let Some(bytes) = unhex(&value["key"]).map(Zeroizing::new) else {
        return Unwrapped::Refused {
            failures,
            code: "biometric_failed",
        };
    };
    let Ok(key) = <[u8; 32]>::try_from(bytes.as_slice()) else {
        return Unwrapped::Refused {
            failures,
            code: "biometric_failed",
        };
    };
    Unwrapped::Key {
        key: Zeroizing::new(key),
        failures,
    }
}

// -- The lock-screen call screen --

/// The call screen shows the call's controls only once it was accepted; it waits on this answer
/// (and gives up by itself if none comes).
fn answer_result(call_id: &str, ok: bool) {
    send("answerResult", json!({ "callId": call_id, "ok": ok }));
}

/// An Accept that never reaches the call: its screen hears so at once.
fn refuse_answer(call_id: &str, action: CallAction) {
    if matches!(action, CallAction::Accept(_)) && !call_id.is_empty() {
        answer_result(call_id, false);
    }
}

fn act(env: &mut JNIEnv<'_>, call_id: &JString<'_>, action: CallAction) {
    let Ok(call_id) = env.get_string(call_id).map(String::from) else {
        return;
    };
    if call_id.is_empty() || call_id.len() > 128 {
        refuse_answer(&call_id, action);
        return;
    }
    match ACT.get() {
        Some(act) => act(call_id, action),
        None => refuse_answer(&call_id, action),
    }
}

/// The lock-screen call screen's Decline (`LockedCallActivity.nativeDecline`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_LockedCallActivity_nativeDecline(
    mut env: JNIEnv<'_>,
    _: JObject<'_>,
    call_id: JString<'_>,
) {
    act(&mut env, &call_id, CallAction::Decline);
}

/// Accept on the lock screen when calls do not ask for the phone's unlock.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_LockedCallActivity_nativeAccept(
    mut env: JNIEnv<'_>,
    _: JObject<'_>,
    call_id: JString<'_>,
    video: tauri::tao::platform::android::prelude::jni::sys::jboolean,
) {
    act(&mut env, &call_id, CallAction::Accept(video != 0));
}

/// Hang up an answered call from the lock-screen call screen.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_LockedCallActivity_nativeHangUp(
    mut env: JNIEnv<'_>,
    _: JObject<'_>,
    call_id: JString<'_>,
) {
    act(&mut env, &call_id, CallAction::HangUp);
}

/// Mute or unmute an answered call from the lock-screen call screen.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_LockedCallActivity_nativeMute(
    mut env: JNIEnv<'_>,
    _: JObject<'_>,
    call_id: JString<'_>,
    muted: tauri::tao::platform::android::prelude::jni::sys::jboolean,
) {
    act(&mut env, &call_id, CallAction::Mute(muted != 0));
}

/// The lock-screen Accept, once the phone was unlocked (`MainActivity.nativeAcceptCall`). Only a
/// call that still rings here with that id is accepted.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_yappers_app_MainActivity_nativeAcceptCall(
    mut env: JNIEnv<'_>,
    _: JObject<'_>,
    call_id: JString<'_>,
    video: tauri::tao::platform::android::prelude::jni::sys::jboolean,
) {
    act(&mut env, &call_id, CallAction::Accept(video != 0));
}
