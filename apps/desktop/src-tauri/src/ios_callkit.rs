//! CallKit acts only on the exact call currently owned here; it never unlocks the app.
use crate::account_host::AccountRuntime;
use crate::state::{DesktopState, encode_id};
use hub_app::{DmCallDirection, DmCallPhase};
use serde_json::{Value, json};
use std::sync::Arc;
use tauri::{AppHandle, Listener, Manager};

pub(crate) async fn action(
    state: &DesktopState,
    action: &str,
    id: &str,
    muted: bool,
    authorized: bool,
    video: bool,
) -> Value {
    let view = *state.subscribe_dm_call().borrow();
    let Some(view) = view.filter(|v| encode_id(v.call_id.as_bytes()) == id) else {
        return json!({"ok": false});
    };
    let ringing = view.direction == DmCallDirection::Incoming && view.phase == DmCallPhase::Ringing;
    let ok = match action {
        "prepare" if ringing => {
            return json!({"ok": true, "requiresUnlock": state.lock_calls_require_unlock()});
        }
        "accept" if ringing && (!state.lock_calls_require_unlock() || authorized) => {
            state.dm_call_accept_ringing(id, video).await.is_ok()
        }
        "end" if ringing => state.dm_call_decline_ringing(id).await.is_ok(),
        "end" => state.dm_call_hang_up_own(id).await.is_ok(),
        "mute" => state.dm_call_mute_own(id, muted).await.is_ok(),
        _ => false,
    };
    json!({"ok": ok})
}

fn changed(app: &AppHandle) {
    let Some(state) = crate::account_host::current(app.app_handle()) else {
        return;
    };
    let view = *state.subscribe_dm_call().borrow();
    let locked = state
        .app_lock_status()
        .map_or(true, |status| status.locked());
    let event = view.map_or(json!({"callId": null}), |view| {
        let peer = encode_id(view.peer_account_id.as_bytes());
        json!({
            "callId": encode_id(view.call_id.as_bytes()),
            "ringing": view.direction == DmCallDirection::Incoming && view.phase == DmCallPhase::Ringing,
            "caller": crate::background_notify::ios_caller(&peer, locked),
            "video": view.video,
        })
    });
    crate::ios_push::deliver(0, event);
}

/// Process-wide: an app-lock change re-sends the open account's call, with or without the
/// caller's name.
pub(crate) fn listen_app_lock(app: &AppHandle) {
    let lock_app = app.clone();
    app.listen(
        crate::app_lock_commands::APP_LOCK_CHANGED_EVENT,
        move |_| changed(&lock_app),
    );
}

/// Per account (H3): follows this runtime's call, so after a swap CallKit hears the new
/// account's calls. The task ends with the runtime.
pub(crate) fn spawn(app: AppHandle, runtime: &Arc<AccountRuntime>) {
    let mut calls = runtime.state().subscribe_dm_call();
    let mut turned_away = runtime.state().app().dm_calls().subscribe_turned_away();
    changed(&app);
    runtime.spawn("ios-callkit", async move {
        loop {
            tokio::select! {
                result = calls.changed() => {
                    if result.is_err() {
                        return;
                    }
                    changed(&app);
                }
                result = turned_away.changed() => {
                    if result.is_err() {
                        return;
                    }
                    match *turned_away.borrow_and_update() {
                        hub_app::RingTurnedAway::AnsweredElsewhere => {
                            crate::ios_push::deliver(0, json!({"answeredElsewhere": true}));
                        }
                        hub_app::RingTurnedAway::Cancelled => {
                            crate::ios_push::deliver(0, json!({"cancelled": true}));
                        }
                        hub_app::RingTurnedAway::None | hub_app::RingTurnedAway::Refused => {}
                    }
                }
            }
        }
    });
}
