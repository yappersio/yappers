//! The soundboard's log for the bot swarm (soundboard S6, test-only, under
//! `swarm-hooks`): every play this device sends or hears, in any call, is
//! appended as one JSON line to `soundboard.jsonl` beside `voice.jsonl`,
//! with the call's soundboard counters as they stand after it.
//!
//! A line's `event` is `played` (this device sent it), `heard` (it played
//! here) or `dropped_muted` (the local master or the sender's mute dropped
//! it); `counters` carries `played`, `heard`, `droppedMuted`,
//! `droppedMissing`, `rateLimited` and `droppedInvalid`, which also count
//! what sends no event (a play refused here or by a listener, a clip this
//! device does not have), and `voiceActivity`, the speech frames the call's
//! capture chain counted, which a play never moves.

use std::{
    io::Write,
    path::PathBuf,
    sync::{Arc, Weak},
    time::{SystemTime, UNIX_EPOCH},
};

use hub_app::SoundboardCounters;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::state::DesktopState;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// `counters` as the log and the bot's `soundboard_state` show them; `null`
/// outside a call.
fn soundboard_counters_json(counters: Option<(SoundboardCounters, u64)>) -> Value {
    counters.map_or(Value::Null, |(counters, voice_activity)| {
        json!({
            "voiceActivity": voice_activity,
            "played": counters.played,
            "heard": counters.heard,
            "droppedMuted": counters.dropped_muted,
            "droppedMissing": counters.dropped_missing,
            "rateLimited": counters.rate_limited,
            "droppedInvalid": counters.dropped_invalid,
        })
    })
}

/// The current call's soundboard counters, as [`soundboard_counters_json`]
/// shows them.
pub async fn soundboard_counters(state: &DesktopState) -> Value {
    soundboard_counters_json(state.soundboard_counters().await)
}

/// Appends `state`'s plays to `path` from now on, until the state goes.
pub fn install_soundboard_log(state: &Arc<DesktopState>, path: PathBuf) {
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    else {
        return;
    };
    let mut plays = state.subscribe_soundboard_played();
    let state: Weak<DesktopState> = Arc::downgrade(state);
    tokio::spawn(async move {
        loop {
            let event = match plays.recv().await {
                Ok(event) => event,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            };
            let Some(state) = state.upgrade() else {
                return;
            };
            let play = serde_json::to_value(&event).unwrap_or(Value::Null);
            let kind = if play["local"] == true {
                "played"
            } else if play["muted"] == true {
                "dropped_muted"
            } else {
                "heard"
            };
            let line = json!({
                "atMs": now_ms(),
                "event": kind,
                "play": play,
                "counters": soundboard_counters(&state).await,
            });
            drop(state);
            if writeln!(file, "{line}").is_err() {
                return;
            }
        }
    });
}
