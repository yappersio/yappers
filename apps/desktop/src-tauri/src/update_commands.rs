//! Optional updates never participate in startup or touch the account store.
use serde::Serialize;
use tauri::AppHandle;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateConfiguration {
    version: String,
    endpoint: String,
    insecure: bool,
    configured: bool,
    install_restarts: bool,
    previous_error: Option<String>,
}

#[tauri::command]
pub fn update_configuration(app: AppHandle) -> UpdateConfiguration {
    let config = app.config();
    let updater = config.plugins.0.get("updater");
    UpdateConfiguration {
        install_restarts: cfg!(windows),
        previous_error: {
            #[cfg(windows)]
            {
                crate::windows_update::configuration_ready(&app)
            }
            #[cfg(not(windows))]
            {
                None
            }
        },
        version: app.package_info().version.to_string(),
        endpoint: updater
            .and_then(|v| v["endpoints"][0].as_str())
            .unwrap_or("")
            .into(),
        insecure: updater
            .and_then(|v| v["dangerousInsecureTransportProtocol"].as_bool())
            .unwrap_or(false),
        configured: updater
            .and_then(|v| v["pubkey"].as_str())
            .is_some_and(|s| !s.is_empty()),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop {
    use super::*;
    mod authenticity;
    mod bounded_download;
    #[cfg(any(target_os = "macos", test))]
    mod macos_recovery;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    };
    use tauri::{Emitter, State};
    use tauri_plugin_updater::{Update, UpdaterExt};
    use tokio::sync::Notify;

    fn updater_failure(error: tauri_plugin_updater::Error) -> String {
        use tauri_plugin_updater::Error;
        tracing::warn!(%error, "App update failed");
        match error {
            Error::Io(_) | Error::TempDirNotFound | Error::TempDirNotOnSameMountPoint => {
                "update_disk"
            }
            Error::Minisign(_) | Error::Base64(_) | Error::SignatureUtf8(_) => "update_signature",
            Error::Reqwest(ref e) if e.is_decode() => "update_invalid",
            Error::Reqwest(_) | Error::Network(_) => "update_offline",
            Error::EmptyEndpoints | Error::InsecureTransportProtocol => "update_configuration",
            Error::AuthenticationFailed | Error::DebInstallFailed | Error::PackageInstallFailed => {
                "update_installer"
            }
            _ => "update_invalid",
        }
        .into()
    }

    #[derive(Default)]
    pub struct DesktopUpdateState(Mutex<Option<Transfer>>, AtomicU64);
    struct Transfer {
        operation: u64,
        cancel: Arc<Notify>,
        finished: Arc<Notify>,
        cancelled: Arc<AtomicBool>,
        ready: Option<(Update, Vec<u8>)>,
    }
    #[derive(Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Progress {
        downloaded: usize,
        total: Option<u64>,
    }

    #[tauri::command]
    pub async fn download_update(
        app: AppHandle,
        state: State<'_, DesktopUpdateState>,
        version: String,
        operation: u64,
    ) -> Result<(), String> {
        let cancel = Arc::new(Notify::new());
        let cancelled = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(Notify::new());
        {
            let mut slot = state.0.lock().map_err(|_| "update_busy")?;
            if operation <= state.1.load(Ordering::Acquire) {
                return Err("update_cancelled".into());
            }
            if slot.is_some() {
                return Err("update_busy".into());
            }
            *slot = Some(Transfer {
                operation,
                cancel: cancel.clone(),
                finished: finished.clone(),
                cancelled: cancelled.clone(),
                ready: None,
            });
        }
        let work = async {
            let update = app
                .updater_builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .map_err(updater_failure)?
                .check()
                .await
                .map_err(updater_failure)?
                .ok_or("update_changed")?;
            if update.version != version {
                return Err("update_changed".into());
            }
            let tls = hub_net::endpoint::web_tls_client_config().map_err(|_| "update_offline")?;
            let mut client = reqwest::Client::builder()
                .tls_backend_preconfigured(tls)
                .timeout(std::time::Duration::from_secs(15 * 60));
            if update.no_proxy {
                client = client.no_proxy();
            } else if let Some(proxy) = &update.proxy {
                client = client.proxy(
                    reqwest::Proxy::all(proxy.as_str()).map_err(|_| "update_configuration")?,
                );
            }
            let response = client
                .build()
                .map_err(|_| "update_configuration")?
                .get(update.download_url.clone())
                .headers(update.headers.clone())
                .header(reqwest::header::ACCEPT, "application/octet-stream")
                .send()
                .await
                .map_err(|_| "update_offline")?
                .error_for_status()
                .map_err(|_| "update_offline")?;
            let bytes = bounded_download::read(
                response,
                bounded_download::MAX_UPDATE_PACKAGE_BYTES,
                |downloaded, total| {
                    let _ = app.emit("hub:update-progress", Progress { downloaded, total });
                },
            )
            .await
            .map_err(str::to_owned)?;
            let config = app.config();
            let pubkey = config
                .plugins
                .0
                .get("updater")
                .and_then(|value| value["pubkey"].as_str())
                .ok_or("update_configuration")?;
            authenticity::verify(
                &bytes,
                &update.signature,
                pubkey,
                &update.version,
                env!("HUB_DESKTOP_BUILD_TIMESTAMP")
                    .parse()
                    .expect("build timestamp"),
            )
            .map_err(str::to_owned)?;
            Ok::<_, String>((update, bytes))
        };
        let result = tokio::select! { biased;
            _ = cancel.notified() => Err("update_cancelled".into()),
            result = work => result,
        };
        let mut slot = state.0.lock().map_err(|_| "update_busy")?;
        let result = match result {
            Ok(ready) if !cancelled.load(Ordering::Acquire) => {
                if let Some(transfer) = slot.as_mut() {
                    transfer.ready = Some(ready);
                }
                Ok(())
            }
            result => {
                *slot = None;
                result.map(|_| ()).and(Err("update_cancelled".into()))
            }
        };
        finished.notify_one();
        result
    }

    #[tauri::command]
    pub async fn cancel_update(
        state: State<'_, DesktopUpdateState>,
        operation: u64,
    ) -> Result<(), String> {
        let finished = {
            let mut slot = state.0.lock().map_err(|_| "update_busy")?;
            state.1.fetch_max(operation, Ordering::AcqRel);
            if let Some(transfer) = slot.as_ref() {
                if transfer.operation != operation {
                    return Ok(());
                }
                transfer.cancelled.store(true, Ordering::Release);
                transfer.cancel.notify_one();
                if transfer.ready.is_some() {
                    *slot = None;
                    None
                } else {
                    Some(transfer.finished.clone())
                }
            } else {
                None
            }
        };
        if let Some(finished) = finished {
            finished.notified().await;
        }
        Ok(())
    }

    #[tauri::command]
    pub async fn install_update(
        app: AppHandle,
        state: State<'_, DesktopUpdateState>,
    ) -> Result<(), String> {
        let ready = state
            .0
            .lock()
            .map_err(|_| "update_busy")?
            .take()
            .and_then(|t| {
                if t.cancelled.load(Ordering::Acquire) {
                    None
                } else {
                    t.ready
                }
            })
            .ok_or("update_cancelled")?;
        // Download has already verified the signature. Tauri stages the installer before exit.
        tauri::async_runtime::spawn_blocking(move || {
            #[cfg(windows)]
            {
                crate::windows_update::stage(&app, &ready.1, &ready.0.version)
            }
            #[cfg(target_os = "macos")]
            {
                use tauri::Manager;
                let executable =
                    tauri::utils::platform::current_exe().map_err(|_| "update_disk")?;
                let bundle = executable
                    .ancestors()
                    .find(|path| path.extension().is_some_and(|extension| extension == "app"))
                    .ok_or("update_disk")?;
                let recovery = app
                    .path()
                    .app_local_data_dir()
                    .map_err(|_| "update_disk")?
                    .join("update-recovery");
                std::fs::create_dir_all(&recovery).map_err(|_| "update_disk")?;
                let unique = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|_| "update_disk")?
                    .as_nanos();
                macos_recovery::install(
                    bundle,
                    &recovery.join(format!("{unique}")),
                    macos_recovery::copy_bundle,
                    || ready.0.install(ready.1).map_err(updater_failure),
                )
            }
            #[cfg(not(any(windows, target_os = "macos")))]
            {
                let _ = app;
                ready.0.install(ready.1).map_err(updater_failure)
            }
        })
        .await
        .map_err(|error| {
            tracing::warn!(%error, "App update installer task failed");
            "update_internal".to_owned()
        })?
    }
}
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use desktop::*;

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
pub fn download_update() -> Result<(), String> {
    Err("desktop_updates_unavailable".into())
}
#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
pub fn cancel_update() -> Result<(), String> {
    Err("desktop_updates_unavailable".into())
}
#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
pub fn install_update() -> Result<(), String> {
    Err("desktop_updates_unavailable".into())
}
