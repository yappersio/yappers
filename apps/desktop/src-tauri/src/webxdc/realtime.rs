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
    atomic::{AtomicU64, Ordering},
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
    /// Dropping it ends the send worker.
    outgoing: mpsc::Sender<Vec<u8>>,
}

/// Where the view's channel stands.
#[derive(Default)]
enum Channel {
    #[default]
    Idle,
    /// A join runs; a leave meanwhile makes it leave as it lands.
    Joining,
    Live(Box<Live>),
}

/// The view's one realtime channel.
#[derive(Default)]
pub(crate) struct RealtimeLink {
    channel: Mutex<Channel>,
    next_generation: AtomicU64,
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
    /// session. A view that is live or
    /// joining already stays as it is. A refusal (busy, full) is told to the
    /// chrome.
    pub(crate) fn join(
        self: &Arc<Self>,
        state: &Arc<DesktopState>,
        app: Option<&AppHandle>,
        account: AccountId,
        instance_hex: &str,
    ) -> Result<(), RealtimeDrop> {
        let instance =
            hub_app::webxdc::decode_instance_hex(instance_hex).ok_or(RealtimeDrop::Invalid)?;
        let Some(app) = app.cloned() else {
            return Err(RealtimeDrop::Unavailable);
        };
        let Some(runtime) = account_host::current_runtime(&app) else {
            return Err(RealtimeDrop::Unavailable);
        };
        {
            let mut channel = self.lock();
            if !matches!(*channel, Channel::Idle) {
                return Ok(());
            }
            *channel = Channel::Joining;
        }
        let link = Arc::clone(self);
        let state = Arc::clone(state);
        let instance_hex = instance_hex.to_owned();
        let spawner = Arc::clone(&runtime);
        runtime.spawn("webxdc-realtime-join", async move {
            let joined = state.webxdc_realtime_join(account, instance).await;
            // The guard never lives across an await: settle under it, answer after.
            let answer = {
                let mut channel = link.lock();
                let still_wanted = matches!(*channel, Channel::Joining);
                match joined {
                    Ok(joined) if still_wanted => {
                        let generation = link.next_generation.fetch_add(1, Ordering::Relaxed);
                        let (outgoing, queued) = mpsc::channel::<Vec<u8>>(OUTGOING_FRAMES);
                        spawner.spawn(
                            "webxdc-realtime-send",
                            send_worker(
                                Arc::clone(&state),
                                account,
                                instance,
                                joined.carrier,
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
                            outgoing,
                        }));
                        Ok(())
                    }
                    Ok(joined) => {
                        drop(channel);
                        state.webxdc_realtime_leave(account, instance, joined.carrier);
                        return;
                    }
                    Err(refusal) => {
                        if still_wanted {
                            *channel = Channel::Idle;
                        }
                        Err(refusal)
                    }
                }
            };
            match answer {
                Ok(()) => {
                    announce(&app, &state, &instance_hex, true, None);
                    tell_view(&app, &instance_hex, None).await;
                }
                Err(refusal) => {
                    if matches!(refusal, RealtimeRefusal::Busy | RealtimeRefusal::Full) {
                        announce(&app, &state, &instance_hex, false, Some(refusal.reason()));
                    }
                    tell_view(&app, &instance_hex, Some(refusal.reason())).await;
                }
            }
        });
        Ok(())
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
    /// still running leaves as it lands.
    pub(crate) fn leave(&self) {
        let previous = std::mem::take(&mut *self.lock());
        let Channel::Live(live) = previous else {
            return;
        };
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

/// Sends what the view hands over, one frame at a time, on the channel's
/// path; a frame the network cannot take is dropped.
async fn send_worker(
    state: Arc<DesktopState>,
    account: AccountId,
    instance: WebxdcInstanceId,
    carrier: RealtimeCarrier,
    mut queued: mpsc::Receiver<Vec<u8>>,
) {
    while let Some(frame) = queued.recv().await {
        let sent = match carrier {
            RealtimeCarrier::AppRoom => state.webxdc_room_realtime_send(account, instance, frame),
            RealtimeCarrier::Channel => {
                state.webxdc_channel_realtime_send(account, instance, frame)
            }
            RealtimeCarrier::Dm => state
                .webxdc_realtime_send(account, instance, frame)
                .await
                .map(|_| ()),
        };
        if let Err(error) = sent {
            tracing::debug!(?error, "a mini app realtime frame was dropped");
        }
    }
}

/// Hands every received frame to the view while it shows the instance.
async fn receive_pump(
    link: Arc<RealtimeLink>,
    app: AppHandle,
    instance_hex: String,
    generation: u64,
    mut frames: mpsc::Receiver<Vec<u8>>,
) {
    while let Some(frame) = frames.recv().await {
        let script = receive_script(&frame);
        if super::runner::evaluate_in_view(&app, instance_hex.clone(), script)
            .await
            .is_err()
        {
            // The view went away: the frame is gone with it.
            tracing::debug!("a mini app realtime frame had no view");
        }
    }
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
}
