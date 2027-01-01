use std::{
    future::Future,
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
    time::Duration,
};

use tauri::{
    App, AppHandle, Manager, RunEvent, WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    window::Color,
};

use crate::state::DesktopShutdownOutcome;

pub(crate) const MAIN_WINDOW_LABEL: &str = "main";
const OPEN_MENU_ID: &str = "hub-tray-open";
const QUIT_MENU_ID: &str = "hub-tray-quit";
pub(crate) const TRAY_ID: &str = "hub-main";
const TRAY_TOOLTIP: &str = "Yappers";
/// How long the network shutdown at exit may take before the app exits without it.
#[cfg(not(target_os = "ios"))]
const QUIT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
/// On iOS the exit runs on the main thread inside `applicationWillTerminate`, which has about
/// five seconds in all; past them the watchdog kills the app (0x8BADF00D). The deadhand write and
/// Tauri's own teardown follow the network shutdown inside that same budget.
#[cfg(target_os = "ios")]
const QUIT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
/// The main window starts hidden and the frontend reveals it after its first
/// painted frame (`reveal_main_window`); past this delay it is shown
/// regardless, unless it was revealed or hidden to the tray meanwhile.
const REVEAL_WATCHDOG: Duration = Duration::from_millis(1500);
const CLEAN_EXIT_CODE: i32 = 0;
const DEGRADED_EXIT_CODE: i32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum QuitPhase {
    Running = 0,
    ShuttingDown = 1,
    ReadyToExit = 2,
}

struct QuitCoordinator {
    phase: AtomicU8,
}

impl Default for QuitCoordinator {
    fn default() -> Self {
        Self {
            phase: AtomicU8::new(QuitPhase::Running as u8),
        }
    }
}

impl QuitCoordinator {
    fn begin_shutdown(&self) -> bool {
        self.phase
            .compare_exchange(
                QuitPhase::Running as u8,
                QuitPhase::ShuttingDown as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    fn phase(&self) -> QuitPhase {
        match self.phase.load(Ordering::Acquire) {
            value if value == QuitPhase::Running as u8 => QuitPhase::Running,
            value if value == QuitPhase::ReadyToExit as u8 => QuitPhase::ReadyToExit,
            _ => QuitPhase::ShuttingDown,
        }
    }

    fn mark_ready_to_exit(&self) {
        self.phase
            .store(QuitPhase::ReadyToExit as u8, Ordering::Release);
    }
}

/// Set once the main window has been shown (the frontend's reveal, the
/// watchdog, the tray, a second launch) or hidden to the tray: from then on
/// neither the watchdog nor a late reveal shows it.
#[derive(Default)]
struct RevealLatch {
    revealed: AtomicBool,
}

/// B3/P3: whether the main window was hidden to the tray. Only then may the
/// webview go dormant; a live call leaves it awake while the window stays
/// hidden.
#[derive(Default)]
struct TrayHidden(AtomicBool);

impl TrayHidden {
    fn set(&self, hidden: bool) {
        self.0.store(hidden, Ordering::Release);
    }

    fn get(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

impl RevealLatch {
    /// Sets the latch; true for the first caller only.
    fn claim(&self) -> bool {
        !self.revealed.swap(true, Ordering::AcqRel)
    }

    fn mark(&self) {
        self.revealed.store(true, Ordering::Release);
    }

    async fn watchdog(&self, coordinator: &QuitCoordinator) -> bool {
        tokio::time::sleep(REVEAL_WATCHDOG).await;
        coordinator.phase() == QuitPhase::Running && self.claim()
    }
}

struct TrayMenuItems {
    open: MenuItem<tauri::Wry>,
    quit: MenuItem<tauri::Wry>,
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrayLocale {
    En,
    Tr,
    De,
    Es,
    Fr,
    #[serde(rename = "pt-BR")]
    PtBr,
}

impl TrayLocale {
    fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::En => ("Open Yappers", "Quit"),
            Self::Tr => ("Yappers'ı aç", "Çık"),
            Self::De => ("Yappers öffnen", "Beenden"),
            Self::Es => ("Abrir Yappers", "Salir"),
            Self::Fr => ("Ouvrir Yappers", "Quitter"),
            Self::PtBr => ("Abrir o Yappers", "Sair"),
        }
    }
}

impl TrayLocale {
    /// Says, the first time the window is closed, where the app went and how to end it.
    #[cfg(not(target_os = "macos"))]
    fn closed_to_tray(self) -> (&'static str, &'static str) {
        match self {
            Self::En => (
                "Yappers is still running",
                "Messages and calls keep coming. Open it from the tray icon, or quit it there or in Settings > About.",
            ),
            Self::Tr => (
                "Yappers çalışmaya devam ediyor",
                "Mesajlar ve aramalar gelmeye devam eder. Tepsi simgesinden açabilir, oradan ya da Ayarlar > Hakkında'dan çıkabilirsin.",
            ),
            Self::De => (
                "Yappers läuft weiter",
                "Nachrichten und Anrufe kommen weiter an. Öffne es über das Symbol in der Taskleiste. Beenden kannst du es dort oder unter Einstellungen > Über.",
            ),
            Self::Es => (
                "Yappers sigue abierto",
                "Seguirás recibiendo mensajes y llamadas. Ábrelo desde el icono de la bandeja; puedes salir desde ahí o en Ajustes > Acerca de.",
            ),
            Self::Fr => (
                "Yappers reste ouvert",
                "Les messages et les appels continuent d'arriver. Ouvre-le depuis l'icône de la zone de notification ; tu peux le quitter là ou dans Réglages > À propos.",
            ),
            Self::PtBr => (
                "O Yappers continua aberto",
                "Mensagens e chamadas continuam chegando. Abra pelo ícone da bandeja; você pode sair por lá ou em Configurações > Sobre.",
            ),
        }
    }
}

/// The language the interface last chose for the tray, for a notice the host shows itself.
struct ChosenTrayLocale(std::sync::Mutex<TrayLocale>);

/// The file whose presence says this computer was told once that closing keeps the app running.
#[cfg(not(target_os = "macos"))]
const CLOSED_TO_TRAY_TOLD: &str = "closed-to-tray-told";

/// Shows [`TrayLocale::closed_to_tray`] on the first close on this computer. On macOS an app
/// that outlives its window is what people expect. A notice that could not be noted as shown is
/// still shown: twice is better than never.
#[cfg(not(target_os = "macos"))]
fn tell_closed_to_tray_once(app: &AppHandle) {
    let locale = *app
        .state::<ChosenTrayLocale>()
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(directory) = app.path().app_local_data_dir() {
            let told = directory.join(CLOSED_TO_TRAY_TOLD);
            if told.exists() {
                return;
            }
            if let Err(error) =
                std::fs::create_dir_all(&directory).and_then(|()| std::fs::write(&told, b""))
            {
                tracing::warn!(%error, "the close-to-tray notice could not be noted as shown");
            }
        }
        let (title, body) = locale.closed_to_tray();
        crate::system_notification::show_host_notice(&app, title, body);
    });
}

/// Quits the app as the tray's Quit does: the one way out where a desktop shows no tray.
#[tauri::command]
pub fn quit_app(app: AppHandle) {
    request_quit(&app);
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayLabels {
    open: String,
    quit: String,
}

/// Presentation only: the frontend resolves its existing device language preference.
/// Read back the native menu texts so an isolated native client can verify the update.
#[tauri::command]
pub fn set_tray_locale(app: AppHandle, locale: TrayLocale) -> Result<TrayLabels, String> {
    *app.state::<ChosenTrayLocale>()
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = locale;
    let items = app.state::<TrayMenuItems>();
    let (open, quit) = locale.labels();
    items
        .open
        .set_text(open)
        .map_err(|error| error.to_string())?;
    items
        .quit
        .set_text(quit)
        .map_err(|error| error.to_string())?;
    Ok(TrayLabels {
        open: items.open.text().map_err(|error| error.to_string())?,
        quit: items.quit.text().map_err(|error| error.to_string())?,
    })
}

pub fn install(app: &mut App) -> tauri::Result<()> {
    app.manage(QuitCoordinator::default());
    app.manage(RevealLatch::default());
    app.manage(TrayHidden::default());
    app.manage(ChosenTrayLocale(std::sync::Mutex::new(TrayLocale::En)));
    let open = MenuItem::with_id(app, OPEN_MENU_ID, "Open Yappers", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT_MENU_ID, "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let icon = app
        .default_window_icon()
        .cloned()
        .expect("configured desktop icon must be embedded");
    TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .icon(icon)
        .tooltip(TRAY_TOOLTIP)
        .on_menu_event(|app, event| match event.id().as_ref() {
            OPEN_MENU_ID => show_main_window(app),
            QUIT_MENU_ID => request_quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    app.manage(TrayMenuItems { open, quit });
    crate::window_bounds::install(app);
    spawn_reveal_watchdog(app.handle().clone());
    #[cfg(all(target_os = "windows", not(debug_assertions)))]
    disable_browser_accelerator_keys(app);
    Ok(())
}

fn spawn_reveal_watchdog(app: AppHandle) {
    crate::crash_capture::spawn_logged(async move {
        let latch = app.state::<RevealLatch>();
        let coordinator = app.state::<QuitCoordinator>();
        if !latch.watchdog(&coordinator).await {
            return;
        }
        if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
            app.state::<TrayHidden>().set(false);
            set_webview_dormant(&app, false);
            let _ = window.show();
            let _ = window.eval("window.dispatchEvent(new Event('yappers-main-visible'))");
        }
    });
}

/// The frontend's reveal once its first frame is committed (design-system
/// 2.4): paints the window and its webview in the look's window colour, then
/// shows the main window the first time only, and only while the app runs.
#[tauri::command]
pub fn reveal_main_window(app: AppHandle, red: u8, green: u8, blue: u8) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };
    let _ = window.set_background_color(Some(Color(red, green, blue, 255)));
    if app.state::<QuitCoordinator>().phase() != QuitPhase::Running {
        return;
    }
    if app.state::<RevealLatch>().claim() {
        app.state::<TrayHidden>().set(false);
        set_webview_dormant(&app, false);
        let _ = window.show();
        let _ = window.eval("window.dispatchEvent(new Event('yappers-main-visible'))");
    }
    // The watchdog may have revealed it already. A real frontend first frame still
    // acknowledges the update even while the store is being repaired.
    #[cfg(windows)]
    let _ = crate::windows_update::configuration_ready(&app);
}

/// Brings the main window back, unminimised, shown and focused, as the tray's
/// Open does: the panic shortcut (test round 1, T44) summons a window that sits
/// in the tray before its prompt opens.
#[tauri::command]
pub fn summon_main_window(app: AppHandle) {
    show_main_window(&app);
}

/// Paints the main window and its webview in the look's window colour, so a
/// resize or maximise shows no colour of another look.
#[tauri::command]
pub fn set_main_window_background(app: AppHandle, red: u8, green: u8, blue: u8) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = window.set_background_color(Some(Color(red, green, blue, 255)));
    }
}

/// Release builds switch WebView2's browser accelerator keys off (reload,
/// find, print, zoom, history), behind the frontend's own key guard. Pinch
/// zoom is already off through `zoomHotkeysEnabled: false`.
#[cfg(all(target_os = "windows", not(debug_assertions)))]
fn disable_browser_accelerator_keys(app: &App) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
    use windows_core::Interface;

    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };
    let _ = window.with_webview(|webview| {
        // SAFETY: WebView2 COM calls on the controller Tauri hands to this
        // closure, on the thread that owns it.
        unsafe {
            let Ok(core) = webview.controller().CoreWebView2() else {
                return;
            };
            let Ok(settings) = core.Settings() else {
                return;
            };
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
                let _ = settings.SetAreBrowserAcceleratorKeysEnabled(false);
            }
        }
    });
}

pub fn handle_run_event(app: &AppHandle, event: RunEvent) {
    match event {
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::Focused(foreground),
            ..
        } if label == MAIN_WINDOW_LABEL => {
            crate::invalidation::set_foreground(foreground);
            if let Some(state) = crate::account_host::current(app.app_handle()) {
                if foreground {
                    state.mic_test_hidden(false);
                    state.account_foreground();
                }
                state.foreground_changed(foreground);
            }
        }
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } if should_hide_on_close(&label, app.state::<QuitCoordinator>().phase()) => {
            api.prevent_close();
            if let Some(state) = crate::account_host::current(app.app_handle()) {
                state.mic_test_hidden(true);
                state.foreground_changed(false);
                // #173 D5: hiding to the tray closes the Locked chats session.
                state.chat_lock_close();
                crate::chat_lock_commands::emit_current(app);
            }
            app.state::<RevealLatch>().mark();
            app.state::<TrayHidden>().set(true);
            if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                let _ = window.hide();
            }
            #[cfg(not(target_os = "macos"))]
            tell_closed_to_tray_once(app);
            refresh_dormancy(app);
        }
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::Resized(size),
            ..
        } if label == MAIN_WINDOW_LABEL && (size.width == 0 || size.height == 0) => {
            // #173 D5: minimising closes the Locked chats session; a plain blur does not.
            if app
                .get_webview_window(MAIN_WINDOW_LABEL)
                .and_then(|window| window.is_minimized().ok())
                .unwrap_or(false)
                && let Some(state) = crate::account_host::current(app.app_handle())
            {
                state.chat_lock_close();
                crate::chat_lock_commands::emit_current(app);
            }
        }
        RunEvent::ExitRequested { api, .. } => {
            let phase = app.state::<QuitCoordinator>().phase();
            if should_prevent_exit(phase) {
                api.prevent_exit();
                request_quit(app);
            }
        }
        RunEvent::Exit if app.state::<QuitCoordinator>().phase() != QuitPhase::ReadyToExit => {
            let state = crate::account_host::current(app.app_handle());
            let outcome = crate::shutdown_on_worker(app, QUIT_SHUTDOWN_TIMEOUT);
            let Some(state) = state else {
                app.state::<QuitCoordinator>().mark_ready_to_exit();
                return;
            };
            state.consume_shutdown_outcome(outcome);
        }
        // Clicking a notification, or the Dock icon, activates a Mac app whose window sits hidden
        // in the tray (`system_notification.rs`): show it again.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } => show_main_window(app),
        _ => {}
    }
}

/// B3/P3/P4: re-evaluates the tray-hidden window: a live voice channel, call (ringing included)
/// or share keeps the webview awake; once it ends while the window is still hidden, the webview
/// goes dormant and the host drops its rebuildable caches (B10).
pub(crate) fn refresh_dormancy(app: &AppHandle) {
    if !app.state::<TrayHidden>().get() {
        return;
    }
    let Some(state) = crate::account_host::current(app.app_handle()) else {
        return;
    };
    let sleep = should_sleep_in_tray(true, state.call_or_share_live());
    set_webview_dormant(app, sleep);
    if sleep {
        state.release_idle_caches();
    }
}

/// P3/P4: only a window hidden in the tray and with nothing live may sleep; while a call rings or
/// a voice channel or share runs it stays awake, and it sleeps again once that ends.
const fn should_sleep_in_tray(hidden: bool, live: bool) -> bool {
    hidden && !live
}

/// P3: follows the DM call, voice and screen-share changes while the window sits in the tray, so
/// a call that starts ringing or goes live wakes the webview and one that ends lets it sleep.
/// One watch belongs to one account's runtime and ends with it; a swap starts the next account's.
pub(crate) fn spawn_dormancy_watch(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    let (mut call, mut voice, mut share, mut groups) = (
        state.subscribe_dm_call(),
        state.subscribe_voice_changes(),
        state.subscribe_screen_share(),
        state.subscribe_group_calls(),
    );
    runtime.spawn("dormancy-watch", async move {
        loop {
            tokio::select! {
                changed = call.changed() => if changed.is_err() { return; },
                changed = voice.changed() => if changed.is_err() { return; },
                changed = share.changed() => if changed.is_err() { return; },
                changed = groups.changed() => if changed.is_err() { return; },
            }
            refresh_dormancy(&app);
        }
    });
}

/// Marks the main window shown after any path that shows it: the tray state is cleared and the
/// webview wakes.
pub(crate) fn mark_main_window_shown(app: &AppHandle) {
    app.state::<TrayHidden>().set(false);
    set_webview_dormant(app, false);
}

/// Sets the main webview's visibility and memory target (B3). A no-op where the platform's
/// webview offers neither.
pub(crate) fn set_webview_dormant(app: &AppHandle, dormant: bool) {
    #[cfg(target_os = "windows")]
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, ICoreWebView2_19,
        };
        use windows_core::Interface;
        let _ = window.with_webview(move |webview| {
            // SAFETY: WebView2 COM calls on the controller Tauri hands to this closure, on the
            // thread that owns it.
            unsafe {
                let controller = webview.controller();
                let _ = controller.SetIsVisible(!dormant);
                if let Ok(core) = controller.CoreWebView2()
                    && let Ok(core) = core.cast::<ICoreWebView2_19>()
                {
                    let _ = core.SetMemoryUsageTargetLevel(if dormant {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                    } else {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                    });
                }
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (app, dormant);
}

fn should_hide_on_close(label: &str, phase: QuitPhase) -> bool {
    label == MAIN_WINDOW_LABEL && phase != QuitPhase::ReadyToExit
}

fn should_prevent_exit(phase: QuitPhase) -> bool {
    phase != QuitPhase::ReadyToExit
}

pub(crate) fn show_main_window(app: &AppHandle) {
    // Every summon, tray, second-launch and notification path ends here: an off-screen
    // harness client never comes onto a screen or takes the owner's focus.
    #[cfg(feature = "runtime-e2e")]
    if crate::runtime_e2e::background() {
        return;
    }
    if app.state::<QuitCoordinator>().phase() != QuitPhase::Running {
        return;
    }
    app.state::<RevealLatch>().mark();
    app.state::<TrayHidden>().set(false);
    set_webview_dormant(app, false);
    // Before the page hears that it is visible and asks for its microphone test again.
    if let Some(state) = crate::account_host::current(app) {
        state.mic_test_hidden(false);
    }
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = window.unminimize();
        crate::window_bounds::fit_restored(&window);
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn request_quit(app: &AppHandle) {
    if !app.state::<QuitCoordinator>().begin_shutdown() {
        return;
    }
    // A copied recovery phrase must not outlive the process: its timed clear dies with it.
    crate::recovery_clipboard::clear_now();
    let Some(state) = crate::account_host::current(app.app_handle()) else {
        // The startup picker has no open account, but inactive accounts may still run
        // their light runtimes; stop them, bounded, before the process exits.
        let app = app.clone();
        crate::crash_capture::spawn_logged(async move {
            if let Some(host) = app.try_state::<crate::account_host::AccountHost>()
                && !host
                    .stop_all_inactive_runtimes_within(QUIT_SHUTDOWN_TIMEOUT)
                    .await
            {
                tracing::warn!("light runtimes were still running at the quit deadline");
            }
            app.state::<QuitCoordinator>().mark_ready_to_exit();
            app.exit(CLEAN_EXIT_CODE);
        });
        return;
    };
    let runtime = crate::account_host::current_runtime(app.app_handle());
    let app = app.clone();
    // Shutdown ends a shown pairing code; restore the standing cover before the window goes.
    crate::commands::restore_pairing_code_capture(&app, &state);
    crate::crash_capture::spawn_logged(async move {
        // The last mini-app storage changes sit in the runner's debounced save.
        // Closing writes the final row before the network and the account tasks stop.
        crate::webxdc::close_then(crate::webxdc::close_for_account_change(&app), async {
            if let Some(host) = app.try_state::<crate::account_host::AccountHost>()
                && !host
                    .stop_all_inactive_runtimes_within(QUIT_SHUTDOWN_TIMEOUT)
                    .await
            {
                tracing::warn!("light runtimes were still running at the quit deadline");
            }
            let outcome = finish_shutdown(
                &app.state::<QuitCoordinator>(),
                QUIT_SHUTDOWN_TIMEOUT,
                state.shutdown_network(),
                || state.flush_deadhand_activity(),
            )
            .await;
            if let Some(runtime) = runtime {
                let still_running = runtime
                    .stop_tasks(tokio::time::Instant::now() + QUIT_SHUTDOWN_TIMEOUT)
                    .await;
                if !still_running.is_empty() {
                    tracing::warn!(
                        tasks = ?still_running,
                        "account tasks were still running at the exit deadline"
                    );
                }
            }
            let clean = state.consume_shutdown_outcome(outcome);
            app.exit(shutdown_exit_code(clean));
        })
        .await;
    });
}

async fn finish_shutdown<F>(
    coordinator: &QuitCoordinator,
    timeout: Duration,
    shutdown: F,
    flush_activity: impl FnOnce(),
) -> Option<DesktopShutdownOutcome>
where
    F: Future<Output = DesktopShutdownOutcome>,
{
    let outcome = tokio::time::timeout(timeout, shutdown).await.ok();
    flush_activity();
    coordinator.mark_ready_to_exit();
    outcome
}

const fn shutdown_exit_code(clean: bool) -> i32 {
    if clean {
        CLEAN_EXIT_CODE
    } else {
        DEGRADED_EXIT_CODE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_labels_speak_every_shipped_language() {
        for locale in [
            TrayLocale::En,
            TrayLocale::Tr,
            TrayLocale::De,
            TrayLocale::Es,
            TrayLocale::Fr,
            TrayLocale::PtBr,
        ] {
            let (open, quit) = locale.labels();
            assert!(!open.trim().is_empty());
            assert!(!quit.trim().is_empty());
            #[cfg(not(target_os = "macos"))]
            {
                let (title, body) = locale.closed_to_tray();
                assert!(!title.is_empty() && !body.is_empty());
            }
        }
        assert!(matches!(
            serde_json::from_str::<TrayLocale>("\"pt-BR\""),
            Ok(TrayLocale::PtBr)
        ));
    }

    /// M6: the picker has no open account, but its light runtimes still hold stores. Quit
    /// stops them (bounded) before the process exits.
    #[test]
    fn a_picker_quit_stops_light_runtimes_before_exit() {
        let source = include_str!("window_lifecycle.rs").replace("\r\n", "\n");
        let request_quit = source
            .split_once("fn request_quit(")
            .expect("request_quit is in this file")
            .1;
        let picker = request_quit
            .split_once("let Some(state) = crate::account_host::current(app.app_handle()) else {")
            .expect("the picker branch is in request_quit")
            .1
            .split_once("};")
            .expect("the picker branch ends")
            .0;
        assert!(
            picker.contains("stop_all_inactive_runtimes_within"),
            "the picker quit must stop light runtimes"
        );
        assert!(
            picker.find("stop_all_inactive_runtimes_within").unwrap()
                < picker.find("app.exit(").unwrap(),
            "the lights stop before the process exits"
        );
    }

    #[test]
    fn only_the_first_reveal_shows_the_window() {
        let latch = RevealLatch::default();
        assert!(latch.claim());
        assert!(!latch.claim());
        let hidden_to_tray = RevealLatch::default();
        hidden_to_tray.mark();
        assert!(!hidden_to_tray.claim());
    }

    /// P3/P4: a tray-hidden window sleeps only while nothing live holds it awake.
    #[test]
    fn dormancy_follows_the_tray_and_the_live_call_or_share() {
        assert!(should_sleep_in_tray(true, false));
        assert!(!should_sleep_in_tray(true, true));
        assert!(!should_sleep_in_tray(false, false));
        assert!(!should_sleep_in_tray(false, true));
    }

    /// Finding 8: the dormancy watcher follows one account's runtime, so a swap tears down A's
    /// watch and starts B's. It must not be a once-per-process app service.
    #[test]
    fn the_dormancy_watch_is_started_per_account_not_once_per_process() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let app_services = source
            .split_once("fn start_app_services(")
            .unwrap()
            .1
            .split_once("fn start_account_services(")
            .unwrap()
            .0;
        assert!(!app_services.contains("spawn_dormancy_watch"));
        let account_services = source
            .split_once("fn start_account_services(")
            .unwrap()
            .1
            .split_once("fn spawn_device_cleanup_resume(")
            .unwrap()
            .0;
        assert!(
            account_services
                .contains("window_lifecycle::spawn_dormancy_watch(app.clone(), runtime)")
        );
    }

    #[test]
    fn platform_startup_uses_one_shared_nonblocking_open_task() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let setup = source
            .split_once(".setup(move |app| {")
            .unwrap()
            .1
            .split_once(".invoke_handler(")
            .unwrap()
            .0;
        assert!(!setup.contains("block_on("));
        assert!(!setup.contains("startup.open().await"));
        assert!(setup.contains(
            "#[cfg(any(target_os = \"android\", target_os = \"ios\"))]\n            spawn_startup_open(app.handle().clone());"
        ));
        assert!(
            setup.find("window_lifecycle::install(app)?").unwrap()
                < setup
                    .find("spawn_startup_open(app.handle().clone())")
                    .unwrap()
        );
        let (ready, worker) = source.split_once("fn spawn_startup_open(").unwrap();
        let ready = ready.split_once("app.run(|app, event| {").unwrap().1;
        assert!(ready.contains(
            "#[cfg(not(any(target_os = \"android\", target_os = \"ios\")))]\n        if ready {"
        ));
        assert!(
            ready
                .find("single_instance::release_startup_guard(app)")
                .unwrap()
                < ready.find("spawn_startup_open(app.clone())").unwrap()
        );
        assert_eq!(worker.matches("startup.open().await").count(), 1);
        assert!(worker.contains("crash_capture::spawn_logged(async move"));
        assert!(worker.contains("host.finish_startup_open(&startup, &slot, state, &app).await"));
        assert!(
            worker.find("startup.open().await").unwrap()
                < worker.find("host.finish_startup_open(").unwrap()
        );
        let host = include_str!("account_host.rs").replace("\r\n", "\n");
        let finish_open = host
            .split_once("pub(crate) async fn finish_startup_open(")
            .unwrap()
            .1
            .split_once("\n    }\n")
            .unwrap()
            .0;
        assert!(finish_open.contains("startup.start_app_services_once(app)"));
        assert!(finish_open.contains("runtime.start_services_once(app)"));
        assert!(worker.contains(".backup_exclusion_failed()"));
        assert!(worker.contains("StartupStoreNotice::ios_backup_exclusion_failed"));
        assert!(worker.contains("startup.initial_open_done.send_replace(true)"));
    }

    #[tokio::test]
    async fn a_slow_store_open_does_not_hold_the_window_reveal_watchdog() {
        let coordinator = QuitCoordinator::default();
        let latch = RevealLatch::default();
        let root = tempfile::tempdir().unwrap();
        // Use the store fixture's in-memory data key, independent of an
        // interactive keychain session. The gated open still runs in full.
        hub_store::data_key::for_data_dir(root.path()).unwrap();
        let startup = std::sync::Arc::new(crate::startup_recovery::DesktopStartup::new(
            Some(root.path().to_owned()),
            None,
        ));
        let (release, gate) = std::sync::mpsc::channel();
        *startup.open_gate.lock().unwrap() = Some(gate);
        let opener = startup.clone();
        let opening = tauri::async_runtime::spawn(async move { opener.open().await });
        assert!(
            tokio::time::timeout(Duration::from_secs(5), latch.watchdog(&coordinator))
                .await
                .expect("the watchdog must reveal while open is held")
        );
        assert!(!opening.inner().is_finished());
        release.send(()).unwrap();
        opening
            .await
            .unwrap()
            .expect("released startup store opens");
    }

    #[test]
    fn only_first_explicit_quit_starts_shutdown() {
        let coordinator = QuitCoordinator::default();
        assert!(coordinator.begin_shutdown());
        assert!(!coordinator.begin_shutdown());
        assert_eq!(coordinator.phase(), QuitPhase::ShuttingDown);
        coordinator.mark_ready_to_exit();
        assert_eq!(coordinator.phase(), QuitPhase::ReadyToExit);
    }

    #[test]
    fn main_close_hides_until_explicit_quit() {
        assert!(should_hide_on_close(MAIN_WINDOW_LABEL, QuitPhase::Running));
        assert!(should_hide_on_close(
            MAIN_WINDOW_LABEL,
            QuitPhase::ShuttingDown
        ));
        assert!(!should_hide_on_close(
            MAIN_WINDOW_LABEL,
            QuitPhase::ReadyToExit
        ));
        assert!(!should_hide_on_close("settings", QuitPhase::Running));
    }

    #[test]
    fn exit_is_prevented_until_shutdown_finishes() {
        assert!(should_prevent_exit(QuitPhase::Running));
        assert!(should_prevent_exit(QuitPhase::ShuttingDown));
        assert!(!should_prevent_exit(QuitPhase::ReadyToExit));

        let coordinator = QuitCoordinator::default();
        coordinator.phase.store(u8::MAX, Ordering::Release);
        assert_eq!(coordinator.phase(), QuitPhase::ShuttingDown);
    }

    #[tokio::test]
    async fn shutdown_timeout_still_reaches_ready_to_exit() {
        let coordinator = QuitCoordinator::default();
        assert!(coordinator.begin_shutdown());
        let outcome = finish_shutdown(
            &coordinator,
            Duration::from_millis(1),
            std::future::pending::<DesktopShutdownOutcome>(),
            || {},
        )
        .await;
        assert!(outcome.is_none());
        assert_eq!(coordinator.phase(), QuitPhase::ReadyToExit);
        assert_eq!(shutdown_exit_code(false), DEGRADED_EXIT_CODE);
    }

    #[tokio::test]
    async fn completed_but_degraded_shutdown_is_not_reported_clean() {
        let coordinator = QuitCoordinator::default();
        assert!(coordinator.begin_shutdown());
        let outcome = finish_shutdown(
            &coordinator,
            Duration::from_secs(1),
            std::future::ready(DesktopShutdownOutcome::for_test(false)),
            || {},
        )
        .await;
        assert!(outcome.is_some_and(|outcome| !outcome.is_clean()));
        assert_eq!(coordinator.phase(), QuitPhase::ReadyToExit);
        assert_eq!(shutdown_exit_code(false), DEGRADED_EXIT_CODE);
        assert_eq!(shutdown_exit_code(true), CLEAN_EXIT_CODE);
    }
    #[tokio::test]
    async fn graceful_quit_attempts_activity_flush_even_if_shutdown_times_out() {
        let coordinator = QuitCoordinator::default();
        assert!(coordinator.begin_shutdown());
        let flushed = AtomicBool::new(false);
        let outcome = finish_shutdown(
            &coordinator,
            Duration::from_millis(1),
            std::future::pending::<DesktopShutdownOutcome>(),
            || {
                assert_eq!(coordinator.phase(), QuitPhase::ShuttingDown);
                flushed.store(true, Ordering::Release);
            },
        )
        .await;
        assert!(outcome.is_none());
        assert!(flushed.load(Ordering::Acquire));
        assert_eq!(coordinator.phase(), QuitPhase::ReadyToExit);
    }

    /// DI-5: a quit takes a copied recovery phrase off the clipboard.
    #[test]
    fn quitting_clears_a_copied_recovery_phrase() {
        let source = include_str!("window_lifecycle.rs").replace("\r\n", "\n");
        let request_quit = source.split_once("fn request_quit(").unwrap().1;
        let body = request_quit.split_once("\n}\n").unwrap().0;
        assert!(
            body.contains("recovery_clipboard::clear_now()"),
            "request_quit never clears the clipboard"
        );
    }
}
