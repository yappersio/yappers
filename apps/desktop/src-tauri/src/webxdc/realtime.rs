//! Note 33, S7: one open view's realtime channel (`joinRealtimeChannel`).
//!
//! The view joins through the bridge (`realtime-join`), sends through it
//! (`realtime-send`, base64) and leaves through it (`realtime-leave`); closing
//! the view, the app lock and an account change leave too. A received frame
//! goes into the view as `__webxdcReceiveRealtime`. Nothing is stored: a frame
//! the view cannot take at once, or one the network cannot send at once, is
//! dropped. While a channel is live the main window is told
//! ([`REALTIME_EVENT`]), so the runner's chrome shows "Live", and an app
//! room session that refuses the join says why ("busy", "full").
//!
//! S7r2: an app room's channel is its live session
//! (`ScopedRoomUseCases::join_app_realtime`); joining unlocks the device, so
//! it runs in a task, and a leave while it runs leaves as it lands.
//!
//! Yapps realtime: a group or Space text channel's app is the third carrier
//! ([`RealtimeCarrier::Channel`], `ScopedRoomUseCases::join_app_live`): frames
//! ride the room's sync sessions to the devices live in the same instance.
//! The page API and the "Live" mark are the same for all three.

use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use hub_core::{ids::AccountId, webxdc::WebxdcInstanceId};
use serde::Serialize;
use tauri::AppHandle;
use tokio::sync::mpsc;

use crate::{
    account_host,
    state::{
        DesktopState,
        webxdc::{RealtimeCarrier, RealtimeRefusal},
    },
};

/// The main window event a live channel's start and end send.
pub(crate) const REALTIME_EVENT: &str = "webxdc-realtime";

/// The frames one view hands to its send worker before it drops the next:
/// realtime is never queued past what the network takes at once.
const OUTGOING_FRAMES: usize = 4;

/// What the chrome learns: which instance is live, or that it stopped, and
/// (S7r2) why an app room's live session would not take it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RealtimeChanged {
    instance: String,
    live: bool,
    refused: Option<&'static str>,
}

struct Live {
    /// The receive pump that owns this live channel; a pump from an earlier session must not end it.
    generation: u64,
    account: AccountId,
    instance: WebxdcInstanceId,
    instance_hex: String,
    state: Arc<DesktopState>,
    app: Option<AppHandle>,
    /// The path the channel rides.
    carrier: RealtimeCarrier,
    /// What the page joined for: kept through a pause so resume respects the lock.
    chat_lock: hub_store::ChatLockTarget,
    /// Dropping it ends the send worker.
    outgoing: mpsc::Sender<Vec<u8>>,
    /// Ends with the channel: a frame still queued for either worker goes nowhere.
    session: SessionOwner,
}

/// One live participation. Its workers hand a frame on only while it lasts.
#[derive(Default)]
struct Session {
    ended: Mutex<bool>,
}

impl Session {
    fn lock(&self) -> MutexGuard<'_, bool> {
        self.ended.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn has_ended(&self) -> bool {
        *self.lock()
    }

    /// Runs `work` unless the session ended; an end waits for it, so the work never reaches the
    /// session that comes next.
    fn run<T>(&self, work: impl FnOnce() -> T) -> Option<T> {
        let ended = self.lock();
        (!*ended).then(work)
    }
}

/// The live channel's hold on its session: dropping it ends the session.
struct SessionOwner(Arc<Session>);

impl SessionOwner {
    fn end(&self) {
        *self.0.lock() = true;
    }
}

impl Drop for SessionOwner {
    fn drop(&mut self) {
        self.end();
    }
}

/// A page's joined channel intent: enough to rejoin after a temporary hidden pause.
#[derive(Clone)]
struct Intent {
    account: AccountId,
    instance: WebxdcInstanceId,
    instance_hex: String,
    state: Arc<DesktopState>,
    app: Option<AppHandle>,
    chat_lock: hub_store::ChatLockTarget,
    /// Whether the page already saw its `joined` promise settle (so a failed resume must keep
    /// retrying rather than rejecting it).
    page_joined: bool,
}

/// Where the view's channel stands.
#[derive(Default)]
enum Channel {
    #[default]
    Idle,
    /// A join runs; a leave meanwhile makes it leave as it lands, and a pause makes the
    /// landed session suspend while keeping the page's join intent.
    Joining {
        intent: Box<Intent>,
        paused: bool,
        /// The join that settles this: an earlier one that lands late does not.
        attempt: u64,
    },
    Live(Box<Live>),
    /// The page joined, but a temporary hide tore the network session down. Showing the
    /// page again rejoins for the same intent; an explicit leave clears it.
    Paused(Box<Intent>),
}

/// The view's one realtime channel.
pub(crate) struct RealtimeLink {
    channel: Mutex<Channel>,
    next_generation: AtomicU64,
    /// Whether the page is currently shown; joins requested while hidden wait for resume.
    visible: AtomicBool,
}

impl Default for RealtimeLink {
    fn default() -> Self {
        Self {
            channel: Mutex::new(Channel::default()),
            next_generation: AtomicU64::new(0),
            visible: AtomicBool::new(true),
        }
    }
}

/// Whether a receive pump belongs to the live channel that is still current.
fn owns_generation(current: Option<u64>, generation: u64) -> bool {
    current == Some(generation)
}

/// Why a realtime bridge message was dropped, as the bridge counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RealtimeDrop {
    Unavailable,
    NotJoined,
    TooLarge,
    Busy,
    Invalid,
}

impl RealtimeDrop {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Unavailable => "realtime-unavailable",
            Self::NotJoined => "realtime-not-joined",
            Self::TooLarge => "realtime-too-large",
            Self::Busy => "realtime-busy",
            Self::Invalid => "realtime-invalid",
        }
    }
}

impl RealtimeLink {
    fn lock(&self) -> MutexGuard<'_, Channel> {
        self.channel.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the view's channel is live.
    pub(crate) fn is_live(&self) -> bool {
        matches!(*self.lock(), Channel::Live(_))
    }

    /// Joins the instance's channel in a task of the account's runtime: a
    /// DM's live link, an app room's live session or a text channel's live
    /// session. A view that is live, joining or paused already keeps its
    /// intent; a join requested while hidden waits for resume. A refusal
    /// (busy, full) is told to the chrome.
    pub(crate) fn join(
        self: &Arc<Self>,
        state: &Arc<DesktopState>,
        app: Option<&AppHandle>,
        account: AccountId,
        instance_hex: &str,
        chat_lock: hub_store::ChatLockTarget,
    ) -> Result<(), RealtimeDrop> {
        let instance =
            hub_app::webxdc::decode_instance_hex(instance_hex).ok_or(RealtimeDrop::Invalid)?;
        if !matches!(*self.lock(), Channel::Idle) {
            return Ok(());
        }
        let Some(app) = app.cloned() else {
            return Err(RealtimeDrop::Unavailable);
        };
        let Some(runtime) = account_host::current_runtime(&app) else {
            return Err(RealtimeDrop::Unavailable);
        };
        let intent = Intent {
            account,
            instance,
            instance_hex: instance_hex.to_owned(),
            state: Arc::clone(state),
            app: Some(app.clone()),
            chat_lock,
            page_joined: false,
        };
        let mut channel = self.lock();
        let visible = self.visible.load(Ordering::Relaxed);
        if !matches!(*channel, Channel::Idle) {
            return Ok(());
        }
        if !visible {
            *channel = Channel::Paused(Box::new(intent));
            return Ok(());
        }
        let attempt = self.next_generation.fetch_add(1, Ordering::Relaxed);
        *channel = Channel::Joining {
            intent: Box::new(intent.clone()),
            paused: false,
            attempt,
        };
        drop(channel);
        self.spawn_join(runtime, intent, attempt, app);
        Ok(())
    }

    fn spawn_join(
        self: &Arc<Self>,
        runtime: Arc<crate::account_host::AccountRuntime>,
        intent: Intent,
        attempt: u64,
        app: AppHandle,
    ) {
        let link = Arc::clone(self);
        let spawner = Arc::clone(&runtime);
        let account = intent.account;
        let instance = intent.instance;
        let instance_hex = intent.instance_hex.clone();
        let chat_lock = intent.chat_lock;
        let state = Arc::clone(&intent.state);
        runtime.spawn("webxdc-realtime-join", async move {
            let joined = state.webxdc_realtime_join(account, instance).await;
            // The guard never lives across an await: settle under it, answer after.
            let settled = {
                let mut channel = link.lock();
                let still_wanted = matches!(
                    &*channel,
                    Channel::Joining { attempt: current, .. } if *current == attempt
                );
                match joined {
                    Ok(joined) if still_wanted => {
                        let paused = matches!(&*channel, Channel::Joining { paused: true, .. })
                            || !link.visible.load(Ordering::Relaxed);
                        if paused {
                            state.webxdc_realtime_leave(account, instance, joined.carrier);
                            *channel = Channel::Paused(Box::new(Intent {
                                account,
                                instance,
                                instance_hex: instance_hex.clone(),
                                state: Arc::clone(&state),
                                app: Some(app.clone()),
                                chat_lock,
                                page_joined: true,
                            }));
                            JoinSettled::Paused
                        } else {
                            let generation = link.next_generation.fetch_add(1, Ordering::Relaxed);
                            let (outgoing, queued) = mpsc::channel::<Vec<u8>>(OUTGOING_FRAMES);
                            let session = Arc::new(Session::default());
                            spawner.spawn(
                                "webxdc-realtime-send",
                                send_worker(
                                    Arc::clone(&state),
                                    account,
                                    instance,
                                    joined.carrier,
                                    Arc::clone(&session),
                                    queued,
                                ),
                            );
                            spawner.spawn(
                                "webxdc-realtime-receive",
                                receive_pump(
                                    Arc::clone(&link),
                                    app.clone(),
                                    instance_hex.clone(),
                                    generation,
                                    Arc::clone(&session),
                                    joined.frames,
                                ),
                            );
                            *channel = Channel::Live(Box::new(Live {
                                generation,
                                account,
                                instance,
                                instance_hex: instance_hex.clone(),
                                state: Arc::clone(&state),
                                app: Some(app.clone()),
                                carrier: joined.carrier,
                                chat_lock,
                                outgoing,
                                session: SessionOwner(session),
                            }));
                            JoinSettled::Live
                        }
                    }
                    Ok(joined) => {
                        // The instance has one session: a newer join of this page owns it now.
                        if matches!(&*channel, Channel::Idle | Channel::Paused(_)) {
                            state.webxdc_realtime_leave(account, instance, joined.carrier);
                        }
                        JoinSettled::Dropped
                    }
                    Err(_) if !still_wanted => JoinSettled::Dropped,
                    Err(refusal) => settle_refused(
                        &mut channel,
                        account,
                        instance,
                        instance_hex.clone(),
                        &state,
                        Some(app.clone()),
                        chat_lock,
                        refusal,
                    ),
                }
            };
            match settled {
                JoinSettled::Live => {
                    announce(&app, &state, &instance_hex, true, None);
                    tell_view(&app, &instance_hex, None).await;
                }
                JoinSettled::Paused => {
                    // The page's channel is joined from its point of view; its pending
                    // promise settles, but the chrome does not show a suspended session.
                    tell_view(&app, &instance_hex, None).await;
                }
                JoinSettled::Refused(refusal) => {
                    if matches!(refusal, RealtimeRefusal::Busy | RealtimeRefusal::Full) {
                        announce(&app, &state, &instance_hex, false, Some(refusal.reason()));
                    }
                    tell_view(&app, &instance_hex, Some(refusal.reason())).await;
                }
                JoinSettled::Retry(refusal) => {
                    // The page already believes it is joined. Keep the paused intent so the
                    // next show retries; only tell the chrome why it is temporarily not live.
                    if matches!(refusal, RealtimeRefusal::Busy | RealtimeRefusal::Full) {
                        announce(&app, &state, &instance_hex, false, Some(refusal.reason()));
                    }
                }
                JoinSettled::Dropped => {}
            }
        });
    }

    /// Temporarily suspends the channel (menu, toast or minimize): the network session
    /// leaves, but the page's join intent stays so showing the view can rejoin.
    pub(crate) fn pause(&self) {
        self.visible.store(false, Ordering::Relaxed);
        let mut channel = self.lock();
        if let Channel::Joining { paused, .. } = &mut *channel {
            *paused = true;
            return;
        }
        if !matches!(*channel, Channel::Live(_)) {
            return;
        }
        let previous = std::mem::take(&mut *channel);
        let Channel::Live(live) = previous else {
            return;
        };
        live.session.end();
        live.state
            .webxdc_realtime_leave(live.account, live.instance, live.carrier);
        if let Some(app) = &live.app {
            announce(app, &live.state, &live.instance_hex, false, None);
        }
        *channel = Channel::Paused(Box::new(Intent {
            account: live.account,
            instance: live.instance,
            instance_hex: live.instance_hex,
            state: live.state,
            app: live.app,
            chat_lock: live.chat_lock,
            page_joined: true,
        }));
    }

    /// Shows the view again: a paused channel rejoins for the same intent unless a lock
    /// now covers it. A join already running stops being marked paused.
    pub(crate) fn resume(self: &Arc<Self>) {
        self.visible.store(true, Ordering::Relaxed);
        let intent = {
            let mut channel = self.lock();
            match &mut *channel {
                Channel::Joining { paused, .. } => {
                    *paused = false;
                    return;
                }
                Channel::Paused(intent) => (**intent).clone(),
                _ => return,
            }
        };
        // A lock that came up while suspended never silently reconnects on resume.
        let Some((intent, attempt)) = self.resume_intent(intent) else {
            return;
        };
        let Some(app) = intent.app.clone() else {
            self.abandon(&intent);
            return;
        };
        let Some(runtime) = account_host::current_runtime(&app) else {
            self.abandon(&intent);
            return;
        };
        self.spawn_join(runtime, intent, attempt, app);
    }

    /// Checks the lock and moves the page's paused intent to `Joining`; `None` clears it
    /// when a lock blocks the resume.
    fn resume_intent(&self, intent: Intent) -> Option<(Intent, u64)> {
        if intent.state.chat_lock_blocks(intent.chat_lock) || intent.state.app_ui_locked() {
            let mut channel = self.lock();
            if matches!(
                &*channel,
                Channel::Paused(current)
                    if current.account == intent.account && current.instance == intent.instance
            ) {
                *channel = Channel::Idle;
            }
            return None;
        }
        let mut channel = self.lock();
        if !matches!(
            &*channel,
            Channel::Paused(current)
                if current.account == intent.account && current.instance == intent.instance
        ) {
            return None;
        }
        let attempt = self.next_generation.fetch_add(1, Ordering::Relaxed);
        *channel = Channel::Joining {
            intent: Box::new(intent.clone()),
            paused: false,
            attempt,
        };
        Some((intent, attempt))
    }

    /// A resume whose runtime vanished drops the intent instead of leaving it wedged.
    fn abandon(&self, intent: &Intent) {
        let mut channel = self.lock();
        if matches!(
            &*channel,
            Channel::Joining { intent: current, .. }
                if current.account == intent.account && current.instance == intent.instance
        ) {
            *channel = Channel::Idle;
        }
    }

    /// Hands one frame to the send worker; dropped when the channel is not
    /// live, the frame is over the webxdc size or the worker is still busy.
    pub(crate) fn send(&self, frame: Vec<u8>) -> Result<(), RealtimeDrop> {
        if frame.len() > hub_core::webxdc_realtime::WEBXDC_REALTIME_MAX_BYTES {
            return Err(RealtimeDrop::TooLarge);
        }
        let channel = self.lock();
        let Channel::Live(live) = &*channel else {
            return Err(RealtimeDrop::NotJoined);
        };
        live.outgoing
            .try_send(frame)
            .map_err(|_| RealtimeDrop::Busy)
    }

    /// Leaves the channel: both workers end and the chrome is told; a join
    /// still running leaves as it lands; a paused channel forgets its intent.
    pub(crate) fn leave(&self) {
        let previous = std::mem::take(&mut *self.lock());
        let Channel::Live(live) = previous else {
            return;
        };
        live.session.end();
        live.state
            .webxdc_realtime_leave(live.account, live.instance, live.carrier);
        if let Some(app) = &live.app {
            announce(app, &live.state, &live.instance_hex, false, None);
        }
    }

    /// The channel's frames ended without a leave here (the session was
    /// left elsewhere, a voice join took the device over): it is not live.
    /// A pump from a session that was already replaced leaves the new one alone.
    fn ended(&self, generation: u64) {
        let mut channel = self.lock();
        let current = match &*channel {
            Channel::Live(live) => Some(live.generation),
            _ => None,
        };
        if !owns_generation(current, generation) {
            return;
        }
        let previous = std::mem::take(&mut *channel);
        if let Channel::Live(live) = previous
            && let Some(app) = &live.app
        {
            announce(app, &live.state, &live.instance_hex, false, None);
        }
    }
}

/// How one finished join settled the link.
enum JoinSettled {
    Live,
    Paused,
    Refused(RealtimeRefusal),
    /// A resumed join the page already believes succeeded was refused: keep the paused intent
    /// so the next show retries instead of leaving page and native state out of step.
    Retry(RealtimeRefusal),
    Dropped,
}

/// Settles a refused join. A page that already received its joined answer stays paused for a
/// later show unless a lock now covers it; an unanswered initial join becomes idle so its
/// rejection lets the page leave cleanly.
#[allow(clippy::too_many_arguments)]
fn settle_refused(
    channel: &mut Channel,
    account: AccountId,
    instance: WebxdcInstanceId,
    instance_hex: String,
    state: &Arc<DesktopState>,
    app: Option<AppHandle>,
    chat_lock: hub_store::ChatLockTarget,
    refusal: RealtimeRefusal,
) -> JoinSettled {
    let still_wanted = matches!(
        &*channel,
        Channel::Joining { intent: current, .. }
            if current.account == account && current.instance == instance
    );
    if !still_wanted {
        return JoinSettled::Dropped;
    }
    let page_joined = matches!(
        &*channel,
        Channel::Joining { intent, .. } if intent.page_joined
    );
    let locked = state.chat_lock_blocks(chat_lock) || state.app_ui_locked();
    if page_joined && !locked {
        *channel = Channel::Paused(Box::new(Intent {
            account,
            instance,
            instance_hex,
            state: Arc::clone(state),
            app,
            chat_lock,
            page_joined: true,
        }));
        JoinSettled::Retry(refusal)
    } else {
        *channel = Channel::Idle;
        JoinSettled::Refused(refusal)
    }
}

/// Answers the app's `joined` promise: `None` resolves it, a reason rejects
/// it (`webxdc.js`'s `__webxdcRealtimeJoined`).
async fn tell_view(app: &AppHandle, instance_hex: &str, reason: Option<&'static str>) {
    if super::runner::evaluate_in_view(app, instance_hex.to_owned(), joined_script(reason))
        .await
        .is_err()
    {
        tracing::debug!("a mini app realtime answer had no view");
    }
}

/// Rejects the app's `joined` promise from a bridge message, in a task of
/// the account's runtime; with no runtime there is no view to tell.
pub(crate) fn refuse_now(app: &AppHandle, instance_hex: &str, refusal: RealtimeRefusal) {
    let Some(runtime) = account_host::current_runtime(app) else {
        return;
    };
    let app = app.clone();
    let instance_hex = instance_hex.to_owned();
    runtime.spawn("webxdc-realtime-refuse", async move {
        tell_view(&app, &instance_hex, Some(refusal.reason())).await;
    });
}

/// The script that answers the app's join; the reason is one of three fixed
/// words, so it is written as a plain string literal.
fn joined_script(reason: Option<&'static str>) -> String {
    let argument = reason.map_or_else(|| "null".to_owned(), |reason| format!("\"{reason}\""));
    format!("window.__webxdcRealtimeJoined && window.__webxdcRealtimeJoined({argument});")
}

/// Hands each queued frame on, one at a time, until the queue closes or the session ends; what
/// is still queued then is dropped.
async fn drain<Fut: std::future::Future<Output = ()>>(
    session: &Session,
    mut frames: mpsc::Receiver<Vec<u8>>,
    mut hand_on: impl FnMut(Vec<u8>) -> Fut,
) {
    while let Some(frame) = frames.recv().await {
        if session.has_ended() {
            return;
        }
        hand_on(frame).await;
    }
}

/// Sends what the view hands over, on the channel's path; a frame the network cannot take is
/// dropped.
async fn send_worker(
    state: Arc<DesktopState>,
    account: AccountId,
    instance: WebxdcInstanceId,
    carrier: RealtimeCarrier,
    session: Arc<Session>,
    queued: mpsc::Receiver<Vec<u8>>,
) {
    let (state, held) = (&state, &session);
    drain(&session, queued, |frame| async move {
        let sent = match carrier {
            // These two send on whatever session the account is in now: never on the next one.
            RealtimeCarrier::AppRoom => held
                .run(|| state.webxdc_room_realtime_send(account, instance, frame))
                .unwrap_or(Ok(())),
            RealtimeCarrier::Channel => held
                .run(|| state.webxdc_channel_realtime_send(account, instance, frame))
                .unwrap_or(Ok(())),
            RealtimeCarrier::Dm => state
                .webxdc_realtime_send(account, instance, frame)
                .await
                .map(|_| ()),
        };
        if let Err(error) = sent {
            tracing::debug!(?error, "a mini app realtime frame was dropped");
        }
    })
    .await;
}

/// Hands every received frame to the view while it shows the instance.
async fn receive_pump(
    link: Arc<RealtimeLink>,
    app: AppHandle,
    instance_hex: String,
    generation: u64,
    session: Arc<Session>,
    frames: mpsc::Receiver<Vec<u8>>,
) {
    let (app, instance_hex) = (&app, &instance_hex);
    drain(&session, frames, |frame| async move {
        let script = receive_script(&frame);
        if super::runner::evaluate_in_view(app, instance_hex.clone(), script)
            .await
            .is_err()
        {
            // The view went away: the frame is gone with it.
            tracing::debug!("a mini app realtime frame had no view");
        }
    })
    .await;
    link.ended(generation);
}

/// Tells the page of the account that owns the view; a page bound to another
/// account hears nothing.
fn announce(
    app: &AppHandle,
    state: &DesktopState,
    instance: &str,
    live: bool,
    refused: Option<&'static str>,
) {
    crate::account_events::emit_account(
        app,
        state.event_session_id(),
        REALTIME_EVENT,
        RealtimeChanged {
            instance: instance.to_owned(),
            live,
            refused,
        },
    );
}

/// The script that hands one received frame to the view's channel listener.
fn receive_script(frame: &[u8]) -> String {
    format!(
        "window.__webxdcReceiveRealtime && window.__webxdcReceiveRealtime(\"{}\");",
        data_encoding::BASE64.encode(frame)
    )
}

/// The bytes of one `realtime-send` message's base64 `data`.
pub(crate) fn decode_frame(data: &str) -> Result<Vec<u8>, RealtimeDrop> {
    // 128,000 bytes are at most 170,668 base64 characters.
    if data.len() > hub_core::webxdc_realtime::WEBXDC_REALTIME_MAX_BYTES.div_ceil(3) * 4 {
        return Err(RealtimeDrop::TooLarge);
    }
    data_encoding::BASE64
        .decode(data.as_bytes())
        .map_err(|_| RealtimeDrop::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_handed_over_as_plain_base64_only() {
        let script = receive_script(b"\"</script>");
        assert!(script.contains("\"Ijwvc2NyaXB0Pg==\""));
        assert!(!script.contains("</script>"));
    }

    #[test]
    fn the_largest_frame_decodes_and_a_longer_one_is_refused_unread() {
        let largest = data_encoding::BASE64.encode(&vec![1; 128_000]);
        assert_eq!(decode_frame(&largest).unwrap().len(), 128_000);
        let longer = data_encoding::BASE64.encode(&vec![1; 128_003]);
        assert_eq!(decode_frame(&longer), Err(RealtimeDrop::TooLarge));
        assert_eq!(decode_frame("not base64!"), Err(RealtimeDrop::Invalid));
        assert_eq!(
            RealtimeLink::default().send(vec![0; 128_001]),
            Err(RealtimeDrop::TooLarge)
        );
    }

    #[test]
    fn the_join_answer_is_null_or_one_fixed_reason() {
        assert_eq!(
            joined_script(None),
            "window.__webxdcRealtimeJoined && window.__webxdcRealtimeJoined(null);"
        );
        assert!(
            joined_script(Some(RealtimeRefusal::Busy.reason()))
                .ends_with("__webxdcRealtimeJoined(\"busy\");")
        );
        for refusal in [
            RealtimeRefusal::Busy,
            RealtimeRefusal::Full,
            RealtimeRefusal::Unavailable,
        ] {
            assert!(refusal.reason().chars().all(|c| c.is_ascii_lowercase()));
        }
    }

    #[test]
    fn a_view_that_never_joined_sends_nothing() {
        let link = RealtimeLink::default();
        assert_eq!(link.send(b"x".to_vec()), Err(RealtimeDrop::NotJoined));
        assert!(!link.is_live());
        link.leave();
    }

    #[test]
    fn only_the_current_receive_generation_ends_the_live_channel() {
        let link = RealtimeLink::default();
        let first = link.next_generation.fetch_add(1, Ordering::Relaxed);
        let second = link.next_generation.fetch_add(1, Ordering::Relaxed);
        assert_ne!(first, second);
        assert!(owns_generation(Some(second), second));
        assert!(!owns_generation(Some(second), first));
        assert!(!owns_generation(None, second));
        link.ended(first);
        assert!(!link.is_live());
    }

    fn test_live(
        state: Arc<DesktopState>,
        account: AccountId,
        instance: WebxdcInstanceId,
        chat_lock: hub_store::ChatLockTarget,
    ) -> (Arc<RealtimeLink>, mpsc::Receiver<Vec<u8>>) {
        let instance_hex = hub_app::webxdc::encode_instance_hex(&instance);
        let (outgoing, frames) = mpsc::channel(OUTGOING_FRAMES);
        let link = Arc::new(RealtimeLink::default());
        *link.lock() = Channel::Live(Box::new(Live {
            generation: 1,
            account,
            instance,
            instance_hex,
            state,
            app: None,
            carrier: RealtimeCarrier::Dm,
            chat_lock,
            outgoing,
            session: SessionOwner(Arc::default()),
        }));
        (link, frames)
    }

    /// A hidden view keeps the page's join intent, but drops the network session and
    /// frames until the view resumes; explicit leave clears the intent for good.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pause_keeps_join_intent_until_resume_and_leave_clears_it() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(DesktopState::open(Some(directory.path())).unwrap());
        let account = AccountId::from_bytes([3; 32]);
        let instance = [7_u8; hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES];
        let chat_lock = hub_store::ChatLockTarget::dm(AccountId::from_bytes([9; 32]));
        let (link, mut frames) = test_live(Arc::clone(&state), account, instance, chat_lock);
        assert!(link.is_live());
        assert_eq!(link.send(vec![1]), Ok(()));
        assert_eq!(frames.try_recv().unwrap(), vec![1]);

        link.pause();
        assert!(!link.is_live());
        assert_eq!(link.send(vec![2]), Err(RealtimeDrop::NotJoined));
        assert!(
            matches!(&*link.lock(), Channel::Paused(intent) if intent.account == account && intent.instance == instance)
        );
        // The old receive pump ending must not clear the suspended intent.
        link.ended(1);
        assert!(matches!(&*link.lock(), Channel::Paused(_)));

        // Showing the page turns the paused intent back into a join.
        let intent = match &*link.lock() {
            Channel::Paused(intent) => (**intent).clone(),
            _ => panic!("paused intent"),
        };
        assert!(link.resume_intent(intent).is_some());
        assert!(matches!(
            &*link.lock(),
            Channel::Joining { paused: false, .. }
        ));

        // The resumed join installs a fresh live channel: outgoing and incoming frames flow
        // again for the same intent.
        let resumed = match &*link.lock() {
            Channel::Joining { intent, .. } => (**intent).clone(),
            _ => panic!("joining intent"),
        };
        let (outgoing, mut resumed_frames) = mpsc::channel(OUTGOING_FRAMES);
        *link.lock() = Channel::Live(Box::new(Live {
            generation: 2,
            account: resumed.account,
            instance: resumed.instance,
            instance_hex: resumed.instance_hex,
            state: resumed.state,
            app: resumed.app,
            carrier: RealtimeCarrier::Dm,
            chat_lock: resumed.chat_lock,
            outgoing,
            session: SessionOwner(Arc::default()),
        }));
        assert_eq!(link.send(vec![3]), Ok(()));
        assert_eq!(resumed_frames.try_recv().unwrap(), vec![3]);
        assert!(receive_script(b"peer").contains("__webxdcReceiveRealtime(\"cGVlcg==\")"));

        link.leave();
        assert!(matches!(&*link.lock(), Channel::Idle));
    }

    /// Frames still queued when their session ends are dropped: neither worker hands them to the
    /// session that comes next, and an end waits for the frame on its way.
    #[tokio::test]
    async fn frames_queued_for_an_ended_session_go_nowhere() {
        let owner = SessionOwner(Arc::default());
        let session = Arc::clone(&owner.0);
        let (outgoing, frames) = mpsc::channel(OUTGOING_FRAMES);
        for frame in 1..=3 {
            outgoing.try_send(vec![frame]).unwrap();
        }
        let entered = Arc::new(tokio::sync::Semaphore::new(0));
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let handed = Arc::new(Mutex::new(Vec::new()));
        let worker = {
            let (entered, release, handed) = (
                Arc::clone(&entered),
                Arc::clone(&release),
                Arc::clone(&handed),
            );
            tokio::spawn(async move {
                drain(&session, frames, |frame| {
                    let (entered, release, handed) = (
                        Arc::clone(&entered),
                        Arc::clone(&release),
                        Arc::clone(&handed),
                    );
                    async move {
                        handed.lock().unwrap().push(frame);
                        entered.add_permits(1);
                        release.acquire().await.unwrap().forget();
                    }
                })
                .await;
            })
        };
        entered.acquire().await.unwrap().forget();
        // The channel is replaced while the first frame is on its way.
        drop(owner);
        release.add_permits(3);
        worker.await.unwrap();
        assert_eq!(*handed.lock().unwrap(), vec![vec![1]]);
        drop(outgoing);

        let ended = SessionOwner(Arc::default());
        assert_eq!(ended.0.run(|| 1), Some(1));
        ended.end();
        assert_eq!(ended.0.run(|| 1), None);
    }

    /// Pausing while a join is in flight keeps it paused; resuming before it lands lets
    /// the join go live when it answers.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pause_while_joining_is_remembered_until_resume() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(DesktopState::open(Some(directory.path())).unwrap());
        let account = AccountId::from_bytes([3; 32]);
        let instance = [8_u8; hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES];
        let link = Arc::new(RealtimeLink::default());
        *link.lock() = Channel::Joining {
            intent: Box::new(Intent {
                account,
                instance,
                instance_hex: hub_app::webxdc::encode_instance_hex(&instance),
                state,
                app: None,
                chat_lock: hub_store::ChatLockTarget::dm(AccountId::from_bytes([9; 32])),
                page_joined: false,
            }),
            paused: false,
            attempt: 1,
        };
        link.pause();
        assert!(matches!(
            &*link.lock(),
            Channel::Joining { paused: true, .. }
        ));
        link.resume();
        assert!(matches!(
            &*link.lock(),
            Channel::Joining { paused: false, .. }
        ));
        link.leave();
        assert!(matches!(&*link.lock(), Channel::Idle));
    }

    /// A lock that covers the app while the view is hidden stops the resume from rejoining.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resume_respects_a_chat_lock() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(DesktopState::open(Some(directory.path())).unwrap());
        state.create_account().await.unwrap();
        let locked = AccountId::from_bytes([9; 32]);
        state.chat_lock_set_session_for_test(true);
        state
            .chat_lock_set(
                &format!("dm:{}", crate::state::encode_id(&[9; 32])),
                true,
                crate::state::ChatLockGate {
                    password: None,
                    use_password: true,
                    reason: String::new(),
                },
            )
            .await
            .unwrap();
        state.chat_lock_set_session_for_test(false);
        let chat_lock = hub_store::ChatLockTarget::dm(locked);
        assert!(state.chat_lock_blocks(chat_lock));
        let (link, _frames) = test_live(
            Arc::clone(&state),
            AccountId::from_bytes([3; 32]),
            [7_u8; hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES],
            chat_lock,
        );
        link.pause();
        assert!(matches!(&*link.lock(), Channel::Paused(_)));
        let mut visible = link.visible.load(Ordering::Relaxed);
        assert!(!visible);
        link.resume();
        visible = link.visible.load(Ordering::Relaxed);
        assert!(visible);
        assert!(matches!(&*link.lock(), Channel::Idle));
        link.leave();
    }

    /// A resumed channel refused by a busy/full session keeps its paused intent for the next
    /// show because the page's join promise already resolved; explicit leave still clears it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refused_resume_keeps_paused_intent_for_the_next_show() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(DesktopState::open(Some(directory.path())).unwrap());
        let account = AccountId::from_bytes([3; 32]);
        let instance = [7_u8; hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES];
        let chat_lock = hub_store::ChatLockTarget::dm(AccountId::from_bytes([9; 32]));
        let instance_hex = hub_app::webxdc::encode_instance_hex(&instance);
        let (link, _frames) = test_live(Arc::clone(&state), account, instance, chat_lock);
        link.pause();

        let intent = match &*link.lock() {
            Channel::Paused(intent) => (**intent).clone(),
            _ => panic!("paused intent"),
        };
        assert!(link.resume_intent(intent).is_some());
        let outcome = {
            let mut channel = link.lock();
            settle_refused(
                &mut channel,
                account,
                instance,
                instance_hex.clone(),
                &state,
                None,
                chat_lock,
                RealtimeRefusal::Busy,
            )
        };
        assert!(matches!(outcome, JoinSettled::Retry(RealtimeRefusal::Busy)));
        assert!(matches!(&*link.lock(), Channel::Paused(intent) if intent.page_joined));

        // The next show retries the join again.
        let intent = match &*link.lock() {
            Channel::Paused(intent) => (**intent).clone(),
            _ => panic!("paused retry intent"),
        };
        assert!(link.resume_intent(intent).is_some());
        assert!(matches!(
            &*link.lock(),
            Channel::Joining { paused: false, .. }
        ));

        // Explicit leave clears even a retrying paused intent.
        link.leave();
        assert!(matches!(&*link.lock(), Channel::Idle));
        link.leave();

        // An unanswered initial join is still rejected to the page and becomes idle.
        let mut channel = Channel::Joining {
            intent: Box::new(Intent {
                account,
                instance,
                instance_hex,
                state: Arc::clone(&state),
                app: None,
                chat_lock,
                page_joined: false,
            }),
            paused: false,
            attempt: 1,
        };
        let outcome = settle_refused(
            &mut channel,
            account,
            instance,
            hub_app::webxdc::encode_instance_hex(&instance),
            &state,
            None,
            chat_lock,
            RealtimeRefusal::Full,
        );
        assert!(matches!(
            outcome,
            JoinSettled::Refused(RealtimeRefusal::Full)
        ));
        assert!(matches!(channel, Channel::Idle));
    }
}
