//! The relay choice as Tauri commands and an event (plan slice N1). Each
//! command forwards to its `DesktopState` method; see
//! `state/relay_settings.rs` for the choice, the DTOs and how a change
//! applies. A change may restart the account network, so
//! `set_relay_settings` invalidates the app snapshot whatever its outcome, as
//! the mailbox settings do.
//!
//! ## Events
//!
//! `relay-status-changed` carries `{ status, notice }` at every change of
//! what the account endpoint's relays do, fed by a subscription and never by
//! polling. `notice` is `fell_back` when the custom relays stopped answering
//! and Hub switched to the default ones, `recovered` when a custom relay is
//! used again after that, `last_resort` and `last_resort_ended` when public
//! relays stand in for ours and leave again, `reconnected` when the account
//! endpoint bound again on them, and null otherwise (see `relay_notice`).

use hub_net::{RelayChoice, RelayRouteStatus};
use serde::Serialize;
use tauri::AppHandle;

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::commands::emit_revision;
use crate::state::{RelaySetting, RelaySettingsResponse, RelayStatusDto, RelayTestResponse};

pub(crate) const RELAY_STATUS_EVENT: &str = "relay-status-changed";

#[tauri::command]
pub async fn relay_settings(state: Active) -> Result<RelaySettingsResponse, CommandError> {
    state.relay_settings().await.map_err(Into::into)
}

#[tauri::command]
pub async fn set_relay_settings(
    settings: RelaySetting,
    app: AppHandle,
    state: Active,
) -> Result<RelaySettingsResponse, CommandError> {
    let result = state.set_relay_settings(settings).await;
    emit_revision(&app, &state, state.revision());
    result.map_err(Into::into)
}

/// Answers with the test's outcome, a refused URL included; never fails.
#[tauri::command]
pub async fn test_relay(url: String, state: Active) -> Result<RelayTestResponse, CommandError> {
    Ok(state.test_relay(url).await)
}

/// What a change of the relay status tells the user once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum RelayNotice {
    FellBack,
    Recovered,
    /// n0's public relays came in: none of ours answers (Wave R3).
    LastResort,
    /// They left again: one of ours is back.
    LastResortEnded,
    /// The account endpoint bound again to leave our dead relays behind
    /// (`state/last_resort_rebind.rs`).
    Reconnected,
}

#[derive(Clone, Debug, Serialize)]
struct RelayStatusEvent {
    status: RelayStatusDto,
    notice: Option<RelayNotice>,
}

/// The notice a change to `status` brings, and the fallback still pending
/// after it. `pending` is the relay choice that fell back and has not been
/// recovered from; `current` is the choice of the runtime that published
/// `status`, so a status an old runtime publishes after the user chose other
/// relays is never charged to the new ones. A fallback belongs to
/// the relays that fell back, so a changed choice starts afresh: its relays
/// get their own `fell_back`, and connecting to them brings no `recovered`.
/// Otherwise `fell_back` marks entering a fallback that is not already
/// pending, `recovered` reaching a custom relay while one is (through
/// connecting to it or not), and nothing else brings a notice. Connecting and
/// a stopped network keep a fallback pending, so a restart during one neither
/// repeats nor forgets it; choosing the default relays ends it.
fn relay_notice(
    pending: Option<RelayChoice>,
    current: &RelayChoice,
    status: &RelayRouteStatus,
) -> (Option<RelayChoice>, Option<RelayNotice>) {
    let pending = pending.filter(|fell_back| fell_back == current);
    if matches!(status, RelayRouteStatus::Space { .. })
        && matches!(
            current,
            RelayChoice::Space {
                custom: Some(_),
                ..
            }
        )
    {
        return match pending {
            Some(pending) => (Some(pending), None),
            None => (Some(current.clone()), Some(RelayNotice::FellBack)),
        };
    }
    match status {
        RelayRouteStatus::FallenBack { .. } => match pending {
            Some(pending) => (Some(pending), None),
            None => (Some(current.clone()), Some(RelayNotice::FellBack)),
        },
        RelayRouteStatus::Custom { .. } | RelayRouteStatus::Space { .. } => {
            (None, pending.map(|_| RelayNotice::Recovered))
        }
        RelayRouteStatus::Default => (None, None),
        RelayRouteStatus::Off
        | RelayRouteStatus::CustomConnecting
        | RelayRouteStatus::SpaceConnecting
        | RelayRouteStatus::FallbackConnecting => (pending, None),
    }
}

/// Starts the task that turns relay status changes into the
/// `relay-status-changed` event (see the module doc); it ends once the
/// status publisher is gone.
pub(crate) fn spawn_events(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    let mut statuses = state.subscribe_relay_status();
    runtime.spawn("relay-events", async move {
        // The status the task starts from brings no notice.
        let (mut pending, _, mut last_resort) = {
            let update = statuses.borrow_and_update();
            let (pending, notice) = relay_notice(None, &update.choice, &update.status);
            (pending, notice, update.last_resort)
        };
        while statuses.changed().await.is_ok() {
            let update = statuses.borrow_and_update().clone();
            let (next, notice) = relay_notice(pending.take(), &update.choice, &update.status);
            pending = next;
            // The last resort coming or going is the notice of its own change.
            let notice = match (last_resort, update.last_resort) {
                (false, true) => Some(RelayNotice::LastResort),
                (true, false) if update.status != RelayRouteStatus::Off => {
                    Some(RelayNotice::LastResortEnded)
                }
                _ => notice,
            };
            last_resort = update.last_resort;
            crate::account_events::emit_account(
                &app,
                state.event_session_id(),
                RELAY_STATUS_EVENT,
                &RelayStatusEvent {
                    status: RelayStatusDto::from(&update),
                    notice,
                },
            );
        }
    });
}

/// Starts the task that rebinds the account endpoint once the last resort
/// comes in (`state/last_resort_rebind.rs`), with a `reconnected` notice and
/// a revision after each rebind.
pub(crate) fn spawn_last_resort_rebind(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    runtime.spawn("last-resort-rebind", async move {
        state
            .run_last_resort_rebind(|revision| {
                emit_revision(&app, &state, revision);
                crate::account_events::emit_account(
                    &app,
                    state.event_session_id(),
                    RELAY_STATUS_EVENT,
                    &RelayStatusEvent {
                        status: RelayStatusDto::from(&state.relay_status_now()),
                        notice: Some(RelayNotice::Reconnected),
                    },
                );
            })
            .await;
    });
}

/// Starts the task that restarts a privacy-mode network once the device's private
/// addresses change (`state/private_lan_rebind.rs`), with a revision after each restart.
pub(crate) fn spawn_private_lan_rebind(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    runtime.spawn("private-lan-rebind", async move {
        state
            .run_private_lan_rebind(|revision| emit_revision(&app, &state, revision))
            .await;
    });
}

#[cfg(test)]
mod tests {
    use hub_net::{CustomRelays, RelayChoice, RelayRouteStatus};

    use super::{RelayNotice, relay_notice};

    fn choice(url: &str) -> RelayChoice {
        RelayChoice::Custom(CustomRelays::parse(&[url]).unwrap())
    }

    fn statuses(choice: &RelayChoice) -> (RelayRouteStatus, RelayRouteStatus) {
        let RelayChoice::Custom(custom) = choice else {
            unreachable!("a custom choice")
        };
        let home = custom.urls()[0].clone();
        (
            RelayRouteStatus::Custom { home: home.clone() },
            RelayRouteStatus::FallenBack { home },
        )
    }

    /// Runs `steps` of (the publishing runtime's choice, the status, the
    /// notice expected).
    fn run(steps: Vec<(&RelayChoice, RelayRouteStatus, Option<RelayNotice>)>) {
        let mut pending = None;
        for (index, (current, status, expected)) in steps.into_iter().enumerate() {
            let (next, notice) = relay_notice(pending, current, &status);
            assert_eq!(notice, expected, "step {index}: {status:?}");
            pending = next;
        }
    }

    #[test]
    fn notices_mark_a_fallback_and_the_recovery_once() {
        let a = choice("https://relay.example.org");
        let (custom, fallen_back) = statuses(&a);
        run(vec![
            (&a, RelayRouteStatus::CustomConnecting, None),
            (&a, custom.clone(), None),
            (&a, RelayRouteStatus::CustomConnecting, None),
            (&a, RelayRouteStatus::FallbackConnecting, None),
            (&a, fallen_back.clone(), Some(RelayNotice::FellBack)),
            // The same fallback, after a probe or a default relay swap.
            (&a, RelayRouteStatus::FallbackConnecting, None),
            (&a, fallen_back.clone(), None),
            // A network restart during the fallback, the choice unchanged.
            (&a, RelayRouteStatus::Off, None),
            (&a, RelayRouteStatus::CustomConnecting, None),
            (&a, fallen_back.clone(), None),
            (&a, RelayRouteStatus::CustomConnecting, None),
            (&a, custom.clone(), Some(RelayNotice::Recovered)),
            (&a, custom.clone(), None),
            (&a, fallen_back.clone(), Some(RelayNotice::FellBack)),
            (&a, custom.clone(), Some(RelayNotice::Recovered)),
            // Choosing the default relays ends a fallback without a notice.
            (&a, fallen_back, Some(RelayNotice::FellBack)),
            (&RelayChoice::Default, RelayRouteStatus::Off, None),
            (&RelayChoice::Default, RelayRouteStatus::Default, None),
            (&a, custom, None),
        ]);
    }

    /// A fallback belongs to the relays that fell back: another relay that
    /// connects is no recovery, and another relay that fails falls back on
    /// its own.
    #[test]
    fn a_changed_choice_starts_its_notices_afresh() {
        let a = choice("https://relay.example.org");
        let b = choice("https://other.example.org");
        let (_, a_fallen_back) = statuses(&a);
        let (b_custom, b_fallen_back) = statuses(&b);
        run(vec![
            (&a, a_fallen_back.clone(), Some(RelayNotice::FellBack)),
            (&a, RelayRouteStatus::Off, None),
            (&b, RelayRouteStatus::CustomConnecting, None),
            (&b, b_custom, None),
        ]);
        run(vec![
            (&a, a_fallen_back, Some(RelayNotice::FellBack)),
            (&a, RelayRouteStatus::Off, None),
            (&b, RelayRouteStatus::CustomConnecting, None),
            (&b, RelayRouteStatus::FallbackConnecting, None),
            (&b, b_fallen_back, Some(RelayNotice::FellBack)),
        ]);
    }

    /// The user chose relay B while relay A's monitor still ran (a runtime
    /// shutdown flushes before it stops the monitor). A's fallback is A's:
    /// B connecting afterwards is no recovery.
    #[test]
    fn a_stale_monitor_status_is_charged_to_its_own_relays() {
        let a = choice("https://relay.example.org");
        let b = choice("https://other.example.org");
        let (a_custom, a_fallen_back) = statuses(&a);
        let (b_custom, _) = statuses(&b);
        run(vec![
            (&a, a_custom, None),
            // Saved: B. A's monitor still publishes.
            (&a, RelayRouteStatus::CustomConnecting, None),
            (&a, RelayRouteStatus::FallbackConnecting, None),
            (&a, a_fallen_back, Some(RelayNotice::FellBack)),
            (&a, RelayRouteStatus::Off, None),
            (&b, RelayRouteStatus::CustomConnecting, None),
            (&b, b_custom, None),
        ]);
    }
}
