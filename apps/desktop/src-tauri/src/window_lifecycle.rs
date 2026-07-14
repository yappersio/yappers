use std::{
    future::Future,
    sync::atomic::{AtomicU8, Ordering},
    time::Duration,
};

use tauri::{
    App, AppHandle, Manager, RunEvent, WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

use crate::state::DesktopState;

const MAIN_WINDOW_LABEL: &str = "main";
const OPEN_MENU_ID: &str = "hub-tray-open";
const QUIT_MENU_ID: &str = "hub-tray-quit";
const TRAY_ID: &str = "hub-main";
const QUIT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);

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

pub fn install(app: &mut App) -> tauri::Result<()> {
    app.manage(QuitCoordinator::default());
    let open = MenuItem::with_id(app, OPEN_MENU_ID, "Open Hub", true, None::<&str>)?;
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
        .tooltip("Hub")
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
    Ok(())
}

pub fn handle_run_event(app: &AppHandle, event: RunEvent) {
    match event {
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } if should_hide_on_close(&label, app.state::<QuitCoordinator>().phase()) => {
            api.prevent_close();
            if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                let _ = window.hide();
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
            let _ = tauri::async_runtime::block_on(async {
                tokio::time::timeout(
                    QUIT_SHUTDOWN_TIMEOUT,
                    app.state::<DesktopState>().shutdown_network(),
                )
                .await
            });
        }
        _ => {}
    }
}

fn should_hide_on_close(label: &str, phase: QuitPhase) -> bool {
    label == MAIN_WINDOW_LABEL && phase != QuitPhase::ReadyToExit
}

fn should_prevent_exit(phase: QuitPhase) -> bool {
    phase != QuitPhase::ReadyToExit
}

pub(crate) fn show_main_window(app: &AppHandle) {
    if app.state::<QuitCoordinator>().phase() != QuitPhase::Running {
        return;
    }
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn request_quit(app: &AppHandle) {
    if !app.state::<QuitCoordinator>().begin_shutdown() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _clean = finish_shutdown(
            &app.state::<QuitCoordinator>(),
            QUIT_SHUTDOWN_TIMEOUT,
            app.state::<DesktopState>().shutdown_network(),
        )
        .await;
        app.exit(0);
    });
}

async fn finish_shutdown<F>(coordinator: &QuitCoordinator, timeout: Duration, shutdown: F) -> bool
where
    F: Future<Output = Option<u64>>,
{
    let clean = tokio::time::timeout(timeout, shutdown).await.is_ok();
    coordinator.mark_ready_to_exit();
    clean
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let clean = finish_shutdown(
            &coordinator,
            Duration::from_millis(1),
            std::future::pending(),
        )
        .await;
        assert!(!clean);
        assert_eq!(coordinator.phase(), QuitPhase::ReadyToExit);
    }
}
