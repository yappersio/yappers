//! Note 33, S7: one open view's realtime channel (`joinRealtimeChannel`).
//!
//! The view joins through the bridge (`realtime-join`), sends through it
//! (`realtime-send`, base64) and leaves through it (`realtime-leave`); closing
//! the view, the app lock and an account change leave too. A received frame
//! goes into the view as `__webxdcReceiveRealtime`. Nothing is stored: a frame
//! the view cannot take at once, or one the network cannot send at once, is
//! dropped. While a channel is live the main window is told
//! ([`REALTIME_EVENT`]), so the runner's chrome shows "Live".

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hub_core::{ids::AccountId, webxdc::WebxdcInstanceId};
use serde::Serialize;
use tauri::AppHandle;
use tokio::sync::mpsc;

use crate::{account_host, state::DesktopState};

/// The main window event a live channel's start and end send.
pub(crate) const REALTIME_EVENT: &str = "webxdc-realtime";

/// The frames one view hands to its send worker before it drops the next:
/// realtime is never queued past what the network takes at once.
const OUTGOING_FRAMES: usize = 4;

/// What the chrome learns: which instance is live, or that it stopped.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RealtimeChanged {
    instance: String,
    live: bool,
}

struct Live {
    account: AccountId,
    instance: WebxdcInstanceId,
    instance_hex: String,
    state: Arc<DesktopState>,
    app: Option<AppHandle>,
    /// Dropping it ends the send worker.
    outgoing: mpsc::Sender<Vec<u8>>,
}

/// The view's one realtime channel, live or not.
#[derive(Default)]
pub(crate) struct RealtimeLink {
    live: Mutex<Option<Live>>,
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
    fn lock(&self) -> MutexGuard<'_, Option<Live>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the view's channel is live.
    pub(crate) fn is_live(&self) -> bool {
        self.lock().is_some()
    }

    /// Joins the instance's channel. A view that is live already stays as it
    /// is. Refused for an instance without a live session here (a channel
    /// app's session is not built yet) and when the network is not up.
    pub(crate) fn join(
        &self,
        state: &Arc<DesktopState>,
        app: Option<&AppHandle>,
        account: AccountId,
        instance_hex: &str,
    ) -> Result<(), RealtimeDrop> {
        let mut live = self.lock();
        if live.is_some() {
            return Ok(());
        }
        let instance =
            hub_app::webxdc::decode_instance_hex(instance_hex).ok_or(RealtimeDrop::Invalid)?;
        let Some(runtime) = app.and_then(account_host::current_runtime) else {
            return Err(RealtimeDrop::Unavailable);
        };
        let channel = state
            .webxdc_realtime_join(account, instance)
            .map_err(|_| RealtimeDrop::Unavailable)?;
        let (outgoing, mut queued) = mpsc::channel::<Vec<u8>>(OUTGOING_FRAMES);
        let send_state = Arc::clone(state);
        runtime.spawn("webxdc-realtime-send", async move {
            while let Some(frame) = queued.recv().await {
                if let Err(error) = send_state
                    .webxdc_realtime_send(account, instance, frame)
                    .await
                {
                    tracing::debug!(?error, "a mini app realtime frame was dropped");
                }
            }
        });
        if let Some(app) = app {
            let receive_app = app.clone();
            let target = instance_hex.to_owned();
            let mut frames = channel.frames;
            runtime.spawn("webxdc-realtime-receive", async move {
                while let Some(frame) = frames.recv().await {
                    let script = receive_script(&frame);
                    if super::runner::evaluate_in_view(&receive_app, target.clone(), script)
                        .await
                        .is_err()
                    {
                        // The view went away: the frame is gone with it.
                        tracing::debug!("a mini app realtime frame had no view");
                    }
                }
            });
            announce(app, state, instance_hex, true);
        }
        *live = Some(Live {
            account,
            instance,
            instance_hex: instance_hex.to_owned(),
            state: Arc::clone(state),
            app: app.cloned(),
            outgoing,
        });
        Ok(())
    }

    /// Hands one frame to the send worker; dropped when the channel is not
    /// live, the frame is over the webxdc size or the worker is still busy.
    pub(crate) fn send(&self, frame: Vec<u8>) -> Result<(), RealtimeDrop> {
        if frame.len() > hub_core::webxdc_realtime::WEBXDC_REALTIME_MAX_BYTES {
            return Err(RealtimeDrop::TooLarge);
        }
        let live = self.lock();
        let live = live.as_ref().ok_or(RealtimeDrop::NotJoined)?;
        live.outgoing
            .try_send(frame)
            .map_err(|_| RealtimeDrop::Busy)
    }

    /// Leaves the channel: both workers end and the chrome is told. Nothing
    /// when it is not live.
    pub(crate) fn leave(&self) {
        let Some(live) = self.lock().take() else {
            return;
        };
        live.state
            .webxdc_realtime_leave(live.account, live.instance);
        if let Some(app) = &live.app {
            announce(app, &live.state, &live.instance_hex, false);
        }
    }
}

/// Tells the page of the account that owns the view; a page bound to another
/// account hears nothing.
fn announce(app: &AppHandle, state: &DesktopState, instance: &str, live: bool) {
    crate::account_events::emit_account(
        app,
        state.event_session_id(),
        REALTIME_EVENT,
        RealtimeChanged {
            instance: instance.to_owned(),
            live,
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
    fn a_view_that_never_joined_sends_nothing() {
        let link = RealtimeLink::default();
        assert_eq!(link.send(b"x".to_vec()), Err(RealtimeDrop::NotJoined));
        assert!(!link.is_live());
        link.leave();
    }
}
