//! Deadhand Tauri commands, their event, the wipe's restart and the running
//! inactivity timer (test round 1, T44). Each command forwards to its
//! `DesktopState` method; see `state/deadhand.rs` for the rules, the status
//! and the error codes (a wrong or backed-off password answers the app lock's
//! `app_password_wrong` or `app_password_throttled`, with `retryAtMs`).
//!
//! A wipe never answers: the window hides at once, the keys go, the network
//! winds down, the webview's own storage is cleared and the app restarts at
//! onboarding. The command's promise stays pending until the process ends,
//! as an unlock's would while it runs.
//!
//! ## Event
//!
//! `deadhand-changed` with the whole [`DeadhandStatusResponse`] after every
//! change: a trigger turned on, changed or off, and the app password set,
//! changed or removed (which makes the triggers available, or turns them
//! off), and a successful password or biometric unlock.

use tauri::{AppHandle, Manager};

use crate::account_host::{AccountHost, Active};
use crate::command_error::CommandError;
use crate::state::{DeadhandProofInput, DeadhandStatusResponse, DeadhandTick, DesktopState};

pub(crate) const DEADHAND_CHANGED_EVENT: &str = "deadhand-changed";
const MAIN_WINDOW_LABEL: &str = "main";

#[tauri::command]
pub async fn deadhand_status(state: Active) -> Result<DeadhandStatusResponse, CommandError> {
    // Code review P5 #5: on a runtime worker, never the UI thread; the store read hands the
    // worker's other tasks on.
    hub_app::run_store_work(|| state.deadhand_status()).map_err(Into::into)
}

#[tauri::command]
pub async fn deadhand_set_panic(
    password: String,
    shortcut: Option<String>,
    proof: Option<DeadhandProofInput>,
    app: AppHandle,
    state: Active,
) -> Result<DeadhandStatusResponse, CommandError> {
    let status = state.deadhand_set_panic(password, shortcut, proof).await?;
    emit(&app, &state, &status);
    Ok(status)
}

#[tauri::command]
pub async fn deadhand_set_duress(
    password: String,
    duress_password: Option<String>,
    proof: Option<DeadhandProofInput>,
    app: AppHandle,
    state: Active,
) -> Result<DeadhandStatusResponse, CommandError> {
    let status = state
        .deadhand_set_duress(password, duress_password, proof)
        .await?;
    emit(&app, &state, &status);
    Ok(status)
}

#[tauri::command]
pub async fn deadhand_set_inactivity(
    password: String,
    days: Option<u16>,
    proof: Option<DeadhandProofInput>,
    app: AppHandle,
    state: Active,
) -> Result<DeadhandStatusResponse, CommandError> {
    let status = state.deadhand_set_inactivity(password, days, proof).await?;
    emit(&app, &state, &status);
    Ok(status)
}

/// The panic prompt: the right password wipes and restarts the app, and the
/// call never answers; a wrong one is refused as the app lock refuses it.
#[tauri::command]
pub async fn deadhand_panic(
    password: String,
    app: AppHandle,
    state: Active,
) -> Result<(), CommandError> {
    state.deadhand_confirm_panic(password).await?;
    wipe_and_restart(&app, &state, WipeScope::WholeDevice).await
}

/// Which directories a wipe takes: the whole device (panic and duress) or only
/// the account whose inactivity timer fired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WipeScope {
    WholeDevice,
    ActiveSlot,
}

/// Wipes the scope and restarts, or for an inactivity wipe swaps to the next
/// account. It answers only a refusal, when nothing was destroyed (the wipe's
/// marker could not be written) or another wipe runs already. The window hides
/// before anything else.
pub(crate) async fn wipe_and_restart(
    app: &AppHandle,
    state: &DesktopState,
    scope: WipeScope,
) -> Result<(), CommandError> {
    // A duress or panic wipe retracts delivered notices before anything else: their text must
    // not survive in the OS history after the account and store are gone.
    #[cfg(desktop)]
    crate::system_notification::retract_all(app);
    #[cfg(mobile)]
    crate::push_commands::clear_delivered_notifications();
    // The root marker is durable before anything is destroyed: if the process dies anywhere
    // after the active slot's marker, the next start wipes every remaining slot. A marker that
    // cannot be written is logged and the wipe goes on: it is a second safety net, never a
    // reason to refuse a panic or duress wipe.
    if scope == WipeScope::WholeDevice
        && let Some(host) = app.try_state::<AccountHost>()
    {
        mark_whole_device_wipe_best_effort(&host);
        // Even a marker that could not be written leaves the wipe owning every slot: a
        // reconcile queued before it must not start a light store the wipe cannot lock.
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        host.suspend_inactive_runtimes();
    }
    #[cfg(target_os = "ios")]
    let biometric_alias = crate::ios_biometric::alias(state).ok();
    let active_slot = app
        .try_state::<crate::account_host::AccountHost>()
        .and_then(|host| host.current_slot());
    // An inactivity wipe with another slot only swaps; the window and the shared
    // WebView profile stay, and the reloaded page opens the next account.
    let next_slot = if scope == WipeScope::ActiveSlot {
        active_slot.as_ref().and_then(|active| {
            app.try_state::<crate::account_host::AccountHost>()
                .and_then(|host| host.next_slot_after(active))
        })
    } else {
        None
    };
    let restarts = wipe_restarts(scope, next_slot.is_some());
    let window = app.get_webview_window(MAIN_WINDOW_LABEL);
    let was_visible = window
        .as_ref()
        .is_some_and(|window| window.is_visible().unwrap_or(false));
    if restarts && let Some(window) = &window {
        let _ = window.hide();
    }
    // A light runtime holds its slot's store open and may still write; it stops before any key
    // or directory is destroyed.
    if let Some(host) = app.try_state::<AccountHost>() {
        host.stop_all_inactive_runtimes().await;
    }
    if let Err(error) = state.deadhand_wipe().await {
        if scope == WipeScope::WholeDevice {
            let host = app.try_state::<AccountHost>();
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if let Some(host) = host.as_deref() {
                host.resume_inactive_runtimes();
            }
            clear_wipe_marker_after_failure(host.as_deref(), state.deadhand_wiping());
        }
        restore_wipe_window(was_visible, state.deadhand_wiping(), || {
            if let Some(window) = &window {
                crate::window_lifecycle::mark_main_window_shown(app);
                let _ = window.show();
            }
        });
        return Err(error.into());
    }
    // The active slot's marker and keys are gone: take every other slot now, before the
    // browsing-data clear and the native push teardown add seconds to the window. The wipe
    // clears the root marker only once nothing unmarked survives; otherwise it stays for the
    // next start.
    if scope == WipeScope::WholeDevice
        && let Some(active) = active_slot.as_ref()
        && let Some(host) = app.try_state::<AccountHost>()
    {
        // Local bots live beside the slots and are members of the owner's Spaces; they go before
        // the root marker clears. Mobile has no local bots.
        #[cfg(desktop)]
        if let Some(bots) = app.try_state::<crate::local_bot_commands::LocalBots>() {
            bots.wipe_all(&host.root().join("bots")).await;
        }
        let _ = host.wipe_whole_device_slots(active).await;
    }
    if restarts && let Some(window) = &window {
        let _ = window.clear_all_browsing_data();
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let keep_push = match scope {
        WipeScope::WholeDevice => false,
        WipeScope::ActiveSlot => active_slot.as_ref().is_some_and(|slot| {
            app.try_state::<crate::account_host::AccountHost>()
                .is_some_and(|host| host.another_slot_has_push(slot))
        }),
    };
    #[cfg(any(target_os = "android", target_os = "ios"))]
    crate::received_file_safety::wipe_mobile_caches(app);
    // The native "push is on" flag and the device token go only when no slot
    // still has push on.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if !keep_push {
        crate::push_commands::disable_native_push(app).await;
    }
    #[cfg(target_os = "ios")]
    if let Some(alias) = biometric_alias {
        crate::ios_biometric::delete(alias);
    }
    // The runner still holds the wiped account's state and shows its view. Close it
    // (which writes its final storage row) before the swap shuts the network down,
    // and before a whole-device restart takes the process.
    crate::webxdc::close_then(crate::webxdc::close_for_account_change(app), async {
        if let (Some(active), Some(next)) = (active_slot.as_ref(), next_slot) {
            let active = active.clone();
            // Swap on a task of its own: the old runtime's timer task (this one) is
            // aborted by the swap, and the removal must outlive it.
            let app = app.clone();
            let swap = tauri::async_runtime::spawn(async move {
                let host = app.state::<crate::account_host::AccountHost>();
                if let Err(error) = host.swap_after_wipe(&app, next).await {
                    tracing::warn!(
                        ?error,
                        "the swap after an inactivity wipe failed; restarting"
                    );
                    crate::restart_app(&app).await;
                    return;
                }
                let _ = host.remove_inactive_slot_and_old_data(&active).await;
            });
            let _ = swap.await;
            return Ok(());
        }
        crate::restart_app(app).await;
        std::future::pending().await
    })
    .await
}

/// Whether a wipe restarts the process: only leaving the last slot does. An inactivity wipe
/// with another slot swaps in place and keeps the window and the shared WebView profile.
const fn wipe_restarts(scope: WipeScope, has_next_slot: bool) -> bool {
    !matches!(scope, WipeScope::ActiveSlot) || !has_next_slot
}

/// Writes the whole-device wipe's root marker; a failure is logged and never refuses the wipe.
fn mark_whole_device_wipe_best_effort(host: &AccountHost) {
    if let Err(error) = host.mark_whole_device_wipe() {
        tracing::warn!(
            ?error,
            "the whole-device wipe marker could not be written; the wipe goes on"
        );
    }
}

/// Clears the root marker after a failed wipe only when no other wipe owns this process: the
/// other wipe wrote the marker, and removing it would undo that wipe's crash safety.
fn clear_wipe_marker_after_failure(host: Option<&AccountHost>, wiping: bool) {
    if wiping {
        return;
    }
    if let Some(host) = host {
        let _ = host.clear_whole_device_wipe();
    }
}

// A failed retry must preserve a tray-hidden window, and another wipe owns hiding it.
fn restore_wipe_window(was_visible: bool, wiping: bool, show: impl FnOnce()) {
    if was_visible && !wiping {
        show();
    }
}

/// Sends the current status as `deadhand-changed`, for a change made outside
/// these commands (the app password set, changed or removed).
pub(crate) fn emit_deadhand_status(app: &AppHandle) {
    if let Some(state) = crate::account_host::current(app.app_handle())
        && let Ok(status) = state.deadhand_status()
    {
        emit(app, &state, &status);
    }
}

/// After the desktop state is managed: clears the webview's own storage (and on mobile the
/// file caches outside the data folder) once more when this start finished a wipe (a clear the
/// wiped process asked for may not have landed), and starts the running inactivity timer.
pub(crate) fn install(
    app: &AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    if state.deadhand_wiped_at_start()
        && let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL)
    {
        let _ = window.clear_all_browsing_data();
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if state.deadhand_wiped_at_start() {
        crate::received_file_safety::wipe_mobile_caches(app);
    }
    // The focus or resume that began this start came before the account was open.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let in_front = app
        .get_webview_window(MAIN_WINDOW_LABEL)
        .is_some_and(|window| window.is_focused().unwrap_or(false));
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let in_front = app
        .try_state::<AccountHost>()
        .is_some_and(|host| host.foreground());
    if in_front {
        state.account_foreground();
    }
    let app = app.clone();
    runtime.spawn("deadhand-timer", async move {
        // Code review P5 #7: it sleeps until its next deadline, or until its settings, the
        // password or the lock change; with the timer off it only waits for a change.
        loop {
            if inactivity_timer_step(
                &state,
                state.deadhand_tick_now(),
                wipe_and_restart(&app, &state, WipeScope::ActiveSlot),
            )
            .await
            {
                return;
            }
            let (presence, interval) = state.take_device_presence();
            if presence != 0 {
                let handle = app.clone();
                let active = std::sync::Arc::clone(&state);
                crate::crash_capture::spawn_blocking_logged(move || {
                    if let Some(host) = handle.try_state::<AccountHost>() {
                        host.record_other_accounts(&active, presence, interval);
                    }
                });
            }
            let wait = state.deadhand_next_wait();
            tokio::select! {
                () = state.deadhand_woken().notified() => {}
                () = async {
                    match wait {
                        Some(wait) => tokio::time::sleep(wait).await,
                        None => std::future::pending().await,
                    }
                } => {}
            }
        }
    });
}

/// Only a wipe that owns shutdown ends the timer. A marker-write failure leaves
/// it alive; the owner's bounded deadline wait precedes reevaluating all state.
pub(crate) async fn inactivity_timer_step(
    state: &DesktopState,
    tick: DeadhandTick,
    wipe: impl std::future::Future<Output = Result<(), CommandError>>,
) -> bool {
    if tick == DeadhandTick::Wipe {
        if let Err(error) = wipe.await {
            tracing::warn!(
                ?error,
                "the inactivity wipe could not start; the timer will retry"
            );
            // lock_for_wipe notifies this owner too. Consume that queued wake
            // before it waits, or each failed attempt would immediately wake itself.
            // The next wait reads settings/lock/activity again after this drain.
            let _ =
                tokio::time::timeout(std::time::Duration::ZERO, state.deadhand_woken().notified())
                    .await;
        }
        return state.deadhand_wiping();
    }
    false
}

fn emit(app: &AppHandle, state: &crate::state::DesktopState, status: &DeadhandStatusResponse) {
    crate::account_events::emit_account(
        app,
        state.event_session_id(),
        DEADHAND_CHANGED_EVENT,
        status,
    );
}

#[cfg(test)]
mod visibility_tests {
    use super::{
        WipeScope, clear_wipe_marker_after_failure, mark_whole_device_wipe_best_effort,
        restore_wipe_window, wipe_restarts,
    };
    use crate::account_host::AccountHost;
    use crate::account_slots::SlotId;
    use crate::startup_recovery::WHOLE_DEVICE_WIPE_FILE;
    use std::cell::Cell;

    fn slot(host: &AccountHost, index: usize) -> SlotId {
        SlotId::parse(&host.entries().unwrap()[index].slot).unwrap()
    }

    #[test]
    fn an_inactivity_wipe_swaps_in_place_while_a_last_slot_restarts() {
        assert!(!wipe_restarts(WipeScope::ActiveSlot, true));
        assert!(wipe_restarts(WipeScope::ActiveSlot, false));
        assert!(wipe_restarts(WipeScope::WholeDevice, true));
        assert!(wipe_restarts(WipeScope::WholeDevice, false));
    }

    #[test]
    fn a_root_marker_that_cannot_be_written_does_not_stop_the_wipe() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        let active = slot(&host, 0);
        let other = host.create_slot_for_test(0);
        host.set_active_for_test(&active, 0);
        let other_dir = host.slot_dir(&other).unwrap();
        std::fs::write(
            host.slot_dir(&active).unwrap().join("deadhand.wipe"),
            b"HUBWIPE1",
        )
        .unwrap();
        std::fs::write(other_dir.join("kept"), b"other").unwrap();
        // A directory where the marker file belongs makes `mark_whole_device_wipe` fail.
        std::fs::create_dir(root.path().join(WHOLE_DEVICE_WIPE_FILE)).unwrap();

        mark_whole_device_wipe_best_effort(&host);

        // The wipe still runs; remove the broken marker path first so a finished wipe can clear it.
        std::fs::remove_dir(root.path().join(WHOLE_DEVICE_WIPE_FILE)).unwrap();
        tauri::async_runtime::block_on(host.wipe_whole_device_slots(&active)).unwrap();
        assert!(!other_dir.exists());
    }

    #[test]
    fn a_failed_wipe_keeps_the_marker_another_wipe_wrote() {
        let root = tempfile::tempdir().unwrap();
        let host = AccountHost::open(root.path(), 0);
        host.mark_whole_device_wipe().unwrap();

        clear_wipe_marker_after_failure(Some(&host), true);
        assert!(root.path().join(WHOLE_DEVICE_WIPE_FILE).exists());

        clear_wipe_marker_after_failure(Some(&host), false);
        assert!(!root.path().join(WHOLE_DEVICE_WIPE_FILE).exists());
    }

    #[test]
    fn repeated_failed_wipes_preserve_the_windows_prior_visibility() {
        let shows = Cell::new(0);
        for _ in 0..3 {
            restore_wipe_window(false, false, || shows.set(shows.get() + 1));
        }
        assert_eq!(
            shows.get(),
            0,
            "a tray-hidden window must stay hidden on retries"
        );
        restore_wipe_window(true, false, || shows.set(shows.get() + 1));
        assert_eq!(shows.get(), 1, "a previously visible window is restored");
        restore_wipe_window(true, true, || shows.set(shows.get() + 1));
        assert_eq!(shows.get(), 1, "another wipe keeps the window hidden");
    }
}

#[cfg(test)]
mod tests {

    /// DI-15: the whole-device wipe takes the local bots folder too.
    #[test]
    fn the_whole_device_wipe_takes_the_local_bots() {
        let source = include_str!("deadhand_commands.rs").replace("\r\n", "\n");
        let body = source.split_once("async fn wipe_and_restart(").unwrap().1;
        let body = body.split_once("\n}\n").unwrap().0;
        assert!(
            body.contains("LocalBots") && body.contains("wipe_all("),
            "the whole-device wipe never wipes the local bots"
        );
    }
}
