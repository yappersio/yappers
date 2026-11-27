//! Who is typing, as an event (plan slice S45c, ADR 0055 owner decisions 82
//! and 83): `scoped-typing-changed` carries `{ spaceId, channelId,
//! accountIds }` at every change of a text channel's typers -- the local
//! account left out, the most recent first -- fed by the app's typing
//! subscription and never by polling. A listener keeps each channel's list
//! until the channel's next event and never ends a typer itself: the app
//! ends one eight seconds after its last signal and sends that change. A
//! view shown after a channel's last event reads `scoped_channel_typers`.
//! With typing indicators off nothing is sent.
//!
//! A subscription that falls behind reads every channel's typers afresh:
//! each channel that had typers here and has none now gets its empty event,
//! then every channel with typers its full list.

use std::collections::BTreeSet;

use hub_app::ScopedTypingChange;
use hub_core::ids::{RoomChannelId, RoomId, RoomOperationId};
use tauri::AppHandle;
use tokio::sync::broadcast::error::RecvError;

use crate::state::ScopedChannelTypers;

pub(crate) const SCOPED_TYPING_EVENT: &str = "scoped-typing-changed";

/// The channels this task last told of typers.
type Shown = BTreeSet<(RoomId, RoomChannelId, Option<RoomOperationId>)>;

/// Notes `change` in `shown`.
fn note(shown: &mut Shown, change: &ScopedTypingChange) {
    let key = (change.room_id, change.channel_id, change.thread);
    if change.account_ids.is_empty() {
        shown.remove(&key);
    } else {
        shown.insert(key);
    }
}

/// The changes a lagged task sends from `snapshot`, every channel with
/// typers now: an empty one for each channel of `shown` that has none any
/// more, then `snapshot`, which becomes what is shown.
fn catch_up(shown: &mut Shown, snapshot: Vec<ScopedTypingChange>) -> Vec<ScopedTypingChange> {
    let now: Shown = snapshot
        .iter()
        .filter(|change| !change.account_ids.is_empty())
        .map(|change| (change.room_id, change.channel_id, change.thread))
        .collect();
    let mut changes: Vec<ScopedTypingChange> = shown
        .difference(&now)
        .map(|(room_id, channel_id, thread)| ScopedTypingChange {
            room_id: *room_id,
            channel_id: *channel_id,
            thread: *thread,
            account_ids: Vec::new(),
        })
        .collect();
    changes.extend(snapshot);
    *shown = now;
    changes
}

/// Starts the task that turns typing changes into the
/// `scoped-typing-changed` event (see the module doc); it ends once the
/// app's typing book is gone.
pub(crate) fn spawn_events(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    let mut changes = state.subscribe_typing();
    runtime.spawn("typing-events", async move {
        let mut shown = Shown::new();
        loop {
            let sent = match changes.recv().await {
                Ok(change) => {
                    note(&mut shown, &change);
                    vec![change]
                }
                Err(RecvError::Lagged(_)) => {
                    let snapshot = state.typing_snapshot();
                    catch_up(&mut shown, snapshot)
                }
                Err(RecvError::Closed) => return,
            };
            for change in &sent {
                crate::account_events::emit_account(
                    &app,
                    state.event_session_id(),
                    SCOPED_TYPING_EVENT,
                    &ScopedChannelTypers::from(change),
                );
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use hub_core::ids::AccountId;

    use super::*;

    fn change(room: u8, channel: u8, accounts: &[u8]) -> ScopedTypingChange {
        ScopedTypingChange {
            room_id: RoomId::from_bytes([room; RoomId::BYTE_LEN]),
            channel_id: RoomChannelId::from_bytes([channel; RoomChannelId::BYTE_LEN]),
            thread: None,
            account_ids: accounts
                .iter()
                .map(|byte| AccountId::from_bytes([*byte; AccountId::BYTE_LEN]))
                .collect(),
        }
    }

    /// A lagged task clears every channel it showed that has no typers any
    /// more, then shows the snapshot.
    #[test]
    fn a_lagged_task_catches_up_from_the_snapshot() {
        let mut shown = Shown::new();
        note(&mut shown, &change(1, 1, &[5]));
        note(&mut shown, &change(1, 2, &[6]));
        note(&mut shown, &change(1, 3, &[7]));
        note(&mut shown, &change(1, 3, &[]));

        let sent = catch_up(&mut shown, vec![change(1, 2, &[6, 8]), change(2, 1, &[9])]);
        assert_eq!(
            sent,
            vec![change(1, 1, &[]), change(1, 2, &[6, 8]), change(2, 1, &[9])]
        );
        let key = |room, channel| {
            let empty = change(room, channel, &[]);
            (empty.room_id, empty.channel_id, None)
        };
        assert_eq!(shown, Shown::from([key(1, 2), key(2, 1)]));
        let cleared = catch_up(&mut shown, Vec::new());
        assert_eq!(cleared, vec![change(1, 2, &[]), change(2, 1, &[])]);
        assert!(shown.is_empty());
    }
}
