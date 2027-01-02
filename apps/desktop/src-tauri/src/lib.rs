// With `swarm-hooks` the test-only `swarm_hooks` module re-exports `DesktopState`, whose public
// methods name crate-private types; only the harness sees them, through `Serialize`.
#![cfg_attr(any(feature = "swarm-hooks", desktop), allow(private_interfaces))]
// Without the app (the headless server's build) the commands and windows that use most of the
// state layer are not compiled, so much of it is unused there; the app's build still checks it.
#![cfg_attr(not(feature = "gui"), allow(dead_code, unused_imports))]
// Linux: the netlink types under the network stack nest deep enough that the
// headless bot account and rebind futures pass rustc's default Send-check
// recursion limit of 128 (E0275).
#![recursion_limit = "256"]
#[cfg(feature = "gui")]
mod account_backup_commands;
#[cfg(feature = "gui")]
mod account_events;
#[cfg(feature = "gui")]
mod account_host;
pub mod account_slots;
#[cfg(feature = "gui")]
mod account_slots_commands;
#[cfg(feature = "gui")]
mod activity_commands;
#[cfg(target_os = "android")]
mod android_app_icon;
#[cfg(target_os = "android")]
mod android_audio;
#[cfg(target_os = "android")]
mod android_background;
#[cfg(any(target_os = "android", target_os = "ios"))]
mod android_logs;
#[cfg(target_os = "android")]
mod android_network;
#[cfg(target_os = "android")]
mod android_push;
#[cfg(target_os = "android")]
mod android_vault;
#[cfg(feature = "gui")]
mod app_health_commands;
#[cfg(feature = "gui")]
mod app_icon_commands;
#[cfg(feature = "gui")]
mod app_lock_commands;
#[cfg(feature = "gui")]
mod app_lock_guard;
#[cfg(feature = "gui")]
mod attachment_image_preview_commands;
#[cfg(feature = "gui")]
mod attachment_safety_commands;
#[cfg(feature = "gui")]
mod attachment_thumbnail_commands;
#[cfg(feature = "gui")]
pub mod audio;
mod background_notify;
#[cfg(feature = "gui")]
mod bot_commands;
#[cfg(test)]
mod build_guard;
#[cfg(feature = "gui")]
mod chat_lock_commands;
#[cfg(feature = "gui")]
mod chat_lock_guard;
#[cfg(feature = "gui")]
mod clipboard_text;
mod command_error;
#[cfg(feature = "gui")]
mod commands;
#[cfg(feature = "gui")]
mod community_catalog;
#[cfg(feature = "gui")]
mod composer_attachment_commands;
#[cfg(feature = "gui")]
mod connection_privacy_commands;
mod content_signals;
mod crash_capture;
#[cfg(feature = "gui")]
mod data_export;
#[cfg(feature = "gui")]
mod deadhand_commands;
mod discord_template;
#[cfg(feature = "gui")]
mod discord_template_commands;
#[cfg(feature = "gui")]
mod dm_attachment_commands;
#[cfg(feature = "gui")]
mod dm_call_commands;
#[cfg(feature = "gui")]
mod dm_history_share_commands;
#[cfg(all(windows, feature = "gui"))]
mod file_drop_bridge;
#[cfg(feature = "gui")]
mod friend_request_settings_commands;
#[cfg(feature = "gui")]
mod friend_safety_commands;
#[cfg(feature = "gui")]
mod gif_provider_commands;
#[cfg(feature = "gui")]
mod group_commands;
#[cfg(desktop)]
pub mod headless_account;
#[cfg(desktop)]
mod headless_runtime;
mod heap_trim;
#[cfg(windows)]
#[cfg(feature = "gui")]
mod installer_splash;
mod invalidation;
#[cfg(target_os = "ios")]
mod ios_audio;
#[cfg(any(target_os = "ios", test))]
mod ios_background;
mod ios_background_task;
#[cfg(any(target_os = "ios", test))]
mod ios_backup;
#[cfg(target_os = "ios")]
mod ios_biometric;
#[cfg(target_os = "ios")]
mod ios_callkit;
#[cfg(target_os = "ios")]
mod ios_push;
#[cfg(feature = "gui")]
mod ipc_binary;
mod latency_trace;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[cfg(feature = "gui")]
mod light_runtime;
#[cfg(feature = "gui")]
mod link_preview_commands;
#[cfg(feature = "gui")]
mod link_video_window;
#[cfg(all(desktop, feature = "gui"))]
mod local_bot_commands;
#[cfg(desktop)]
pub mod local_mcp;
#[cfg(feature = "gui")]
mod lock_settings_commands;
mod log_archive;
mod log_capture;
mod log_redaction;
#[cfg(feature = "gui")]
mod mailbox_commands;
#[cfg(feature = "gui")]
mod media_access;
#[cfg(feature = "gui")]
mod mobile_audio_commands;
#[cfg(feature = "gui")]
mod my_yapps;
#[cfg(feature = "gui")]
mod navigation_guard;
mod network;
#[cfg(feature = "gui")]
mod notice_settings_commands;
#[cfg(feature = "gui")]
mod notification_gate_log;
mod presence;
mod projection;
#[cfg(feature = "gui")]
pub mod push_commands;
#[cfg(feature = "gui")]
mod reads_elsewhere;
mod received_file_safety;
#[cfg(feature = "gui")]
mod recovery_clipboard;
#[cfg(feature = "gui")]
mod relay_commands;
#[cfg(feature = "gui")]
mod reporting_commands;
#[cfg(feature = "runtime-e2e")]
#[cfg(feature = "gui")]
mod runtime_e2e;
#[cfg(any(feature = "runtime-e2e", feature = "swarm-hooks"))]
pub mod runtime_mailbox;
#[cfg(feature = "gui")]
mod salvage_commands;
#[cfg(feature = "gui")]
mod save_file_commands;
#[cfg(feature = "gui")]
mod scoped_attachment_commands;
#[cfg(feature = "gui")]
mod scoped_automod_commands;
#[cfg(feature = "gui")]
mod scoped_channel_access_commands;
#[cfg(feature = "gui")]
mod scoped_channel_permission_commands;
#[cfg(feature = "gui")]
mod scoped_commands;
#[cfg(feature = "gui")]
mod scoped_expressions_commands;
#[cfg(feature = "gui")]
mod scoped_moderation_commands;
#[cfg(feature = "gui")]
mod scoped_onboarding_commands;
#[cfg(feature = "gui")]
mod scoped_role_commands;
#[cfg(feature = "gui")]
mod scoped_settings_commands;
#[cfg(feature = "gui")]
mod scoped_voice_commands;
#[cfg(feature = "gui")]
mod scoped_word_filter_commands;
#[cfg(feature = "gui")]
mod screen_share_commands;
#[cfg(desktop)]
#[cfg(feature = "gui")]
mod screen_share_control;
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[cfg(feature = "gui")]
mod screen_share_native_commands;
#[cfg(desktop)]
#[cfg(feature = "gui")]
mod screen_share_overlay;
#[cfg(feature = "gui")]
mod secret_capture;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod seeder_pool;
#[cfg(feature = "gui")]
mod server_link_commands;
#[cfg(feature = "gui")]
mod short_code_commands;
#[cfg(feature = "gui")]
mod signed_catalog;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod single_instance;
#[cfg(feature = "gui")]
mod soundboard_commands;
mod soundboard_pack;
#[cfg(feature = "gui")]
mod space_template_commands;
mod space_template_link;
#[cfg(feature = "gui")]
mod startup_notice_commands;
mod startup_recovery;
mod state;
#[cfg(feature = "gui")]
mod sticker_catalog;
mod sticker_pack_file;
mod sticker_pack_link;
#[cfg(feature = "gui")]
mod storage_compaction_commands;
/// Headless access for the bot swarm test harness (`apps/yappers-swarm`); test-only.
#[cfg(feature = "swarm-hooks")]
#[doc(hidden)]
pub mod swarm_hooks;
#[cfg(feature = "gui")]
mod sync_status_commands;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[cfg(feature = "gui")]
mod system_notification;
#[cfg(feature = "gui")]
mod typing_events;
#[cfg(feature = "gui")]
mod update_commands;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod utc;
mod voice_audio;
#[cfg(any(target_os = "android", test))]
mod voice_idle;
mod web_storage_purge;
#[cfg(feature = "gui")]
mod webview_environment;
mod webview_profile;
#[cfg(feature = "gui")]
mod webxdc;
#[cfg(feature = "gui")]
mod webxdc_catalog;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[cfg(feature = "gui")]
mod window_bounds;
#[cfg(any(target_os = "android", target_os = "ios"))]
#[path = "mobile_lifecycle.rs"]
#[cfg(feature = "gui")]
mod window_lifecycle;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[cfg(feature = "gui")]
mod window_lifecycle;
#[cfg(windows)]
mod windows_presence;
#[cfg(feature = "gui")]
mod windows_startup;
#[cfg(windows)]
#[cfg(feature = "gui")]
mod windows_update;
mod yapp_notify;

#[cfg(feature = "gui")]
use tauri::{AppHandle, Manager};
#[cfg(feature = "gui")]
pub use webview_environment::clear_webview_runtime_overrides;
#[cfg(all(feature = "gui", target_os = "linux"))]
pub use webview_environment::disable_dmabuf_renderer;
#[cfg(all(feature = "gui", target_os = "linux"))]
pub use webview_environment::prefer_x11_backend;

#[cfg(target_os = "ios")]
struct IosNativeHooks {
    install: unsafe extern "C" fn(*mut std::ffi::c_void, *const std::ffi::c_char),
    open_url: unsafe extern "C" fn(*const std::ffi::c_char),
}

#[cfg(target_os = "ios")]
static IOS_NATIVE_HOOKS: std::sync::OnceLock<IosNativeHooks> = std::sync::OnceLock::new();

/// Xcode's entry point supplies Swift functions before starting the Rust app.
#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn hub_ios_register_native_hooks(
    install: unsafe extern "C" fn(*mut std::ffi::c_void, *const std::ffi::c_char),
    open_url: unsafe extern "C" fn(*const std::ffi::c_char),
) {
    let _ = IOS_NATIVE_HOOKS.set(IosNativeHooks { install, open_url });
}

#[cfg(feature = "gui")]
/// Tauri's async runtime with 8 MiB worker stacks instead of tokio's 2 MiB: the account,
/// pairing and Space runtimes poll deep async state, and a stack overflow ends the process
/// without a trace (a device pairing start did on Windows, 2026-10-15).
fn install_async_runtime() {
    const WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;
    let cores = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
    let (workers, blocking) = runtime_thread_limits(cores);
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("yappers-runtime")
        .thread_stack_size(WORKER_STACK_BYTES)
        .worker_threads(workers)
        .max_blocking_threads(blocking)
        .build()
    {
        Ok(runtime) => {
            tauri::async_runtime::set(runtime.handle().clone());
            // It lives as long as the process, as Tauri's own default runtime does.
            std::mem::forget(runtime);
        }
        Err(error) => {
            tracing::warn!(%error, "async runtime with larger stacks unavailable; using Tauri's");
        }
    }
}

/// The async workers and the blocking threads the runtime may use, for `cores` logical
/// cores: a chat client waits on I/O, so a few workers serve it on any machine.
fn runtime_thread_limits(cores: usize) -> (usize, usize) {
    let most = if cfg!(any(target_os = "android", target_os = "ios")) {
        4
    } else {
        6
    };
    (cores.clamp(2, most), 64)
}

#[cfg(feature = "gui")]
/// Runs `work` to its end on an async-runtime worker (8 MiB stack) and waits for it here: the
/// caller -- the main thread at exit -- only polls a join handle, never the deep future itself
/// on its own 1 MiB stack (code review P5 #2). `None` when the task did not finish.
pub(crate) fn block_on_worker<T: Send + 'static>(
    work: impl std::future::Future<Output = T> + Send + 'static,
) -> Option<T> {
    tauri::async_runtime::block_on(tauri::async_runtime::spawn(work)).ok()
}

/// H3/H4: the store lives in a folder of its own inside the app's data folder. The app's data
/// folder itself sits in a parent the app may neither list nor write (Android's `/data/user/0`),
/// so a wipe could not look for moved-aside folders there and Start fresh could not rename it.
/// Inside it, the store's parent is the app's own. Android keeps it under `files`, its usual
/// private files folder.
#[cfg(any(target_os = "android", target_os = "ios", test))]
fn mobile_store_dir(app_data_dir: &std::path::Path) -> std::path::PathBuf {
    if cfg!(target_os = "android") {
        app_data_dir.join("files").join("yappers")
    } else {
        app_data_dir.join("yappers")
    }
}

#[cfg(feature = "gui")]
/// H4: restarts the app after a wipe or a confirmed Start fresh. Android relaunches its activity
/// in a new process; iOS allows no relaunch, so the app ends and the next launch is a fresh
/// start; the desktop restarts as before.
pub(crate) async fn restart_app(app: &AppHandle) {
    // A copied recovery phrase must not outlive the process.
    crate::recovery_clipboard::clear_now();
    // No native mini-app child and no pending storage save may outlive the process.
    crate::webxdc::close_for_account_change(app).await;
    // H1: a harness run owns the restart and starts the client again itself.
    #[cfg(feature = "runtime-e2e")]
    if runtime_e2e::restart_exits() {
        runtime_e2e::exit_for_restart();
    }
    #[cfg(target_os = "android")]
    if !matches!(
        tauri::async_runtime::spawn_blocking(android_background::relaunch).await,
        Ok(true)
    ) {
        tracing::warn!("the Android relaunch was refused; the app exits instead");
    }
    app.request_restart();
}

#[cfg(feature = "gui")]
/// L10: while an app password is set, the OS shows no app content outside the app: Android's
/// window is secure (no screenshots, no recents preview) and iOS covers its app-switcher
/// snapshot. Mirrored at start and on every app lock change. A shown secret (a pairing code,
/// the recovery words) keeps the cover on whatever `enabled` says (`secret_capture`).
pub(crate) fn mirror_privacy_cover(enabled: bool) {
    let enabled = enabled || secret_capture::any_shown();
    #[cfg(target_os = "android")]
    android_background::secure_window(enabled);
    #[cfg(target_os = "ios")]
    {
        unsafe extern "C" {
            fn hub_ios_privacy_cover(enabled: bool);
        }
        // A Cargo-linked symbol (`src/ios_privacy_cover.m`); it hops to the main queue itself.
        unsafe { hub_ios_privacy_cover(enabled) };
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let _ = enabled;
}

#[cfg(feature = "gui")]
/// The network shutdown at exit, on a worker, within `timeout`; `None` past it or without state.
pub(crate) fn shutdown_on_worker(
    app: &AppHandle,
    timeout: std::time::Duration,
) -> Option<state::DesktopShutdownOutcome> {
    let app = app.clone();
    block_on_worker(async move {
        if let Some(host) = app.try_state::<account_host::AccountHost>() {
            host.stop_all_inactive_runtimes().await;
        }
        let runtime = crate::account_host::current_runtime(app.app_handle())?;
        let state = std::sync::Arc::clone(runtime.state());
        let outcome = tokio::time::timeout(timeout, state.shutdown_network())
            .await
            .ok();
        state.flush_deadhand_activity();
        let still_running = runtime
            .stop_tasks(tokio::time::Instant::now() + timeout)
            .await;
        if !still_running.is_empty() {
            tracing::warn!(
                tasks = ?still_running,
                "account tasks were still running at the exit deadline"
            );
        }
        outcome
    })
    .flatten()
}

/// The mobile app is this library, so it names the allocator itself (the desktop binary does in
/// main.rs).
#[cfg(all(mobile, feature = "mimalloc"))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// With `mimalloc`, freed memory goes back to the OS at once rather than after mimalloc's purge
/// delay, and arenas commit on demand: purge delay 0 and arena eager commit off, unless the
/// caller set `MIMALLOC_PURGE_DELAY` or `MIMALLOC_ARENA_EAGER_COMMIT` itself. The binaries call
/// it first thing in `main`.
#[cfg(feature = "mimalloc")]
pub fn tune_mimalloc() {
    // mimalloc.h's `mi_option_e`, the same in v2 and v3; the sys crate names neither.
    const ARENA_EAGER_COMMIT: libmimalloc_sys::mi_option_t = 4;
    const PURGE_DELAY: libmimalloc_sys::mi_option_t = 15;
    for (variable, option) in [
        ("MIMALLOC_PURGE_DELAY", PURGE_DELAY),
        ("MIMALLOC_ARENA_EAGER_COMMIT", ARENA_EAGER_COMMIT),
    ] {
        if std::env::var_os(variable).is_none() {
            // SAFETY: a plain option store; mimalloc reads its options at any time.
            unsafe { libmimalloc_sys::mi_option_set(option, 0) };
        }
    }
}

#[cfg(feature = "gui")]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(all(target_os = "android", feature = "runtime-e2e"))]
    runtime_e2e::load_android_env();
    #[cfg(feature = "runtime-e2e")]
    if let Err(error) = runtime_mailbox::configure_hints() {
        eprintln!("runtime mailbox hints: {error}");
        return;
    }
    #[cfg(windows)]
    if windows_update::handle_helper() {
        return;
    }
    #[cfg(target_os = "ios")]
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    if windows_startup::handle_installer_switch() {
        return;
    }
    // The log ring "Save logs" reads (test round 1, T26); with
    // `HUB_TRACE_LATENCY` set the lines also go to stderr (MC3).
    log_capture::install();
    crash_capture::install();
    install_async_runtime();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let mut context = tauri::generate_context!();
    #[cfg(target_os = "android")]
    let context = tauri::generate_context!();
    #[cfg(target_os = "ios")]
    let mut context = tauri::generate_context!();
    #[cfg(target_os = "ios")]
    for window in &mut context.config_mut().app.windows {
        if window.label == "main" {
            window.visible = true;
        }
    }
    // A runtime-e2e client needs its main page reachable over CDP without the
    // process-wide WebView2 variables that would also reach the raw app view's
    // separate environment.
    #[cfg(all(windows, feature = "runtime-e2e"))]
    webxdc::configure_e2e_main_window(&mut context);
    // Before any window exists, including the installer-splash path's deferred main window.
    #[cfg(all(
        feature = "runtime-e2e",
        not(any(target_os = "android", target_os = "ios"))
    ))]
    if runtime_e2e::background() {
        context
            .config_mut()
            .app
            .windows
            .iter_mut()
            .for_each(runtime_e2e::place_in_background);
    }
    // A data folder that cannot be prepared (no permission, a full disk) still opens the window:
    // the store open below meets the same failure and the startup error screen names it.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let startup_guard = single_instance::prepare_context(&mut context)
        .inspect_err(|error| tracing::error!(%error, "desktop data folder could not be prepared"))
        .ok();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let startup_data_dir = startup_guard
        .as_ref()
        .map(|guard| guard.data_dir().to_path_buf())
        .or_else(single_instance::default_store_path);
    #[cfg(windows)]
    let splash_script = installer_splash::pending_script(startup_data_dir.as_deref());
    #[cfg(windows)]
    if splash_script.is_some() {
        for window in &mut context.config_mut().app.windows {
            if window.label == window_lifecycle::MAIN_WINDOW_LABEL {
                window.create = false;
            }
        }
    }
    // Only the app's own page loads in its webviews; the embed players' frames are the CSP's
    // `frame-src` list (`navigation_guard.rs`).
    let navigation_policy = {
        let config = context.config();
        let frame_src = config
            .app
            .security
            .csp
            .as_ref()
            .map(|csp| navigation_guard::frame_src(&csp.to_string()))
            .unwrap_or_default();
        let dev_url = config.build.dev_url.as_ref().filter(|_| tauri::is_dev());
        navigation_guard::NavigationPolicy::new(&frame_src, dev_url)
    };
    let builder = tauri::Builder::default().plugin(navigation_guard::plugin(navigation_policy));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(update_commands::DesktopUpdateState::default());
    #[cfg(desktop)]
    let builder = builder.manage(local_bot_commands::LocalBots::default());
    #[cfg(target_os = "ios")]
    let builder = builder.plugin(
        tauri::plugin::Builder::<tauri::Wry>::new("ios-runtime")
            .js_init_script("Object.defineProperty(window, '__YAPPERS_IOS__', { value: true });")
            .build(),
    );
    #[cfg(target_os = "android")]
    let builder = builder
        .plugin(android_vault::init())
        .plugin(android_audio::init())
        .plugin(android_background::init())
        .plugin(android_app_icon::init())
        .plugin(android_push::init())
        .plugin(webxdc::android_runner_plugin());
    // Only iOS has a startup notice; it is known once setup prepared the data folder.
    #[cfg(not(target_os = "ios"))]
    let builder = builder.manage(startup_notice_commands::StartupStoreNoticeState::new(None));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
        window_lifecycle::show_main_window(app);
    }));
    #[cfg(not(target_os = "android"))]
    let builder = builder.plugin(tauri_plugin_deep_link::init());
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(tauri_plugin_dialog::init());
    // Push-to-talk's optional system-wide key (plan slice V9): the frontend
    // registers and releases the one shortcut itself.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(tauri_plugin_global_shortcut::Builder::new().build());
    // System notifications (plan slice T5): the frontend sends them itself, with the plugin's
    // default permissions (`capabilities/main.json`). They carry no sound; Hub plays its own.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(tauri_plugin_notification::init());
    // Opening a link in the default browser: the capability allows only http and https URLs. The
    // plugin's own opening of `target="_blank"` links stays off, so a link opens only when the
    // frontend calls for it, after the user confirmed it.
    let builder = builder.plugin(
        tauri_plugin_opener::Builder::new()
            .open_js_links_on_click(false)
            .build(),
    );
    // The macOS/Linux probe has no debugger endpoint on the native child view,
    // so an unsigned runtime-e2e build can drive the hostile fixture from the
    // main page and write its live state to the harness's report path.
    #[cfg(feature = "runtime-e2e")]
    let builder = match webxdc::platform_probe_script() {
        Some(script) => builder.plugin(
            tauri::plugin::Builder::<tauri::Wry>::new("webxdc-platform-probe")
                .js_init_script(script)
                .build(),
        ),
        None => builder,
    };
    #[cfg(all(feature = "runtime-e2e", feature = "webdriver", target_os = "linux"))]
    let builder = builder.plugin(tauri_plugin_wdio_webdriver::init_with_port(
        std::env::var(tauri_plugin_wdio_webdriver::PORT_ENV_VAR)
            .expect("webdriver builds require TAURI_WEBDRIVER_PORT")
            .parse::<std::num::NonZeroU16>()
            .expect("TAURI_WEBDRIVER_PORT must be a nonzero u16")
            .get(),
    ));
    let builder = builder
        .setup(move |app| {
            #[cfg(windows)]
            if let Some(script) = splash_script {
                let config = app
                    .config()
                    .app
                    .windows
                    .iter()
                    .find(|window| window.label == window_lifecycle::MAIN_WINDOW_LABEL)
                    .cloned()
                    .expect("configured main window");
                tauri::WebviewWindowBuilder::from_config(app, &config)?
                    .initialization_script(script)
                    .build()?;
            }
            #[cfg(windows)]
            file_drop_bridge::install(app.handle());
            #[cfg(target_os = "linux")]
            register_appimage_deep_links(app);
            // Plan slice M07i: a bundled operator mailbox route lives here.
            #[cfg(target_os = "ios")]
            ios_push::install(app.handle());
            let resource_dir = app.path().resource_dir().ok();
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let startup_data_dir = Some(mobile_store_dir(&app.path().app_data_dir()?));
            #[cfg(target_os = "android")]
            if let Some(files) = startup_data_dir.as_deref().and_then(std::path::Path::parent) {
                let _ = log_capture::ANDROID_FILES.set(files.to_owned());
            }
            #[cfg(any(target_os = "android", target_os = "ios"))]
            if let Some(profile) = webview_profile::mobile_profile(app) {
                webview_profile::install(profile);
            }
            let _ = startup_recovery::PHASE_APP.set(app.handle().clone());
            let root = startup_data_dir.clone().unwrap_or_else(|| {
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                {
                    single_instance::default_store_path()
                        .or_else(|| {
                            hub_store::DataDir::resolve(None)
                                .ok()
                                .map(|directory| directory.path().to_path_buf())
                        })
                        .unwrap_or_default()
                }
                #[cfg(any(target_os = "android", target_os = "ios"))]
                {
                    std::path::PathBuf::new()
                }
            });
            let startup = startup_recovery::DesktopStartup::new(startup_data_dir, resource_dir);
            app.manage(startup);
            // A root-scope Start fresh moves the whole accounts root before the
            // registry opens again; a slot's own marker is consumed by its open.
            if let Err(error) = startup_recovery::finish_pending_fresh_start(&root) {
                tracing::warn!(%error, "the accounts root fresh start did not finish");
            }
            app.manage(account_host::AccountHost::open(
                &root,
                hub_core::time::unix_now_ms_saturating(),
            ));
            // Local bots have their own stores and run even at the account picker.
            #[cfg(desktop)]
            local_bot_commands::start_ai_bots(app.handle().clone());
            #[cfg(target_os = "ios")]
            {
                install_ios_native_bridge(app);
                install_ios_deep_links(app);
            }
            window_lifecycle::install(app)?;
            #[cfg(windows)]
            if let Some(window) = app.get_webview_window(window_lifecycle::MAIN_WINDOW_LABEL) {
                match window.hwnd() {
                    Ok(hwnd) => windows_presence::set_main_window(hwnd.0 as isize),
                    Err(error) => tracing::warn!(%error, "the main window handle is unavailable for Windows Hello"),
                }
            }
            // Code review L2: endpoints learn of a changed Android network from native code.
            #[cfg(target_os = "android")]
            android_network::install(app.handle());
            #[cfg(target_os = "android")]
            android_push::log_pending_trace();
            #[cfg(any(target_os = "android", target_os = "ios"))]
            spawn_startup_open(app.handle().clone());
            Ok(())
        })
        .invoke_handler(dispatch_ipc(app_lock_guard::guarded(chat_lock_guard::guarded(
            tauri::generate_handler![
            push_commands::push_settings_get,
            push_commands::push_settings_set,
            update_commands::update_configuration,
            update_commands::download_update,
            update_commands::cancel_update,
            update_commands::install_update,
            windows_startup::get_start_with_windows,
            windows_startup::set_start_with_windows,
            mobile_audio_commands::mobile_audio_state,
            background_notify::set_background_notify_policy,
            notice_settings_commands::set_account_notice_policy,
            notice_settings_commands::set_account_notice_language,
            gif_provider_commands::gif_provider_key_set,
            gif_provider_commands::gif_provider_key_presence,
            gif_provider_commands::gif_provider_key_clear,
            gif_provider_commands::gif_provider_page,
            gif_provider_commands::gif_provider_key_test,
            lock_settings_commands::lock_settings_status,
            lock_settings_commands::set_lock_calls_require_unlock,
            lock_settings_commands::biometric_unlock_enable,
            lock_settings_commands::biometric_unlock_disable,
            lock_settings_commands::app_unlock_biometric,
            mobile_audio_commands::mobile_audio_set_speaker,
            startup_notice_commands::get_startup_store_notice,
            startup_notice_commands::acknowledge_startup_store_notice,
            account_slots_commands::accounts_bind_ui,
            account_slots_commands::accounts_list,
            account_slots_commands::web_storage_purge_pending,
            account_slots_commands::web_storage_purge_ack,
            account_slots_commands::accounts_add,
            account_slots_commands::accounts_switch,
            account_slots_commands::accounts_remove,
            account_slots_commands::accounts_rename,
            account_slots_commands::accounts_set_auto_open,
            account_slots_commands::accounts_set_while_inactive,
            account_slots_commands::accounts_avatar,
            commands::accounts_report_unread,
            startup_recovery::retry_startup_open,
            startup_recovery::get_startup_phase,
            startup_recovery::move_data_aside_and_restart,
            startup_recovery::recover_data_and_restart,
            startup_recovery::export_data_folder,
            startup_recovery::reset_revoked_device,
            salvage_commands::salvage_status,
            salvage_commands::salvage_scan,
            salvage_commands::salvage_import,
            salvage_commands::salvage_skip,
            salvage_commands::list_old_data,
            salvage_commands::delete_old_data,
            commands::get_desktop_build_provenance,
            webxdc::webxdc_platform_status,
            webxdc::webxdc_open,
            webxdc::webxdc_close,
            webxdc::webxdc_set_visible,
            webxdc::webxdc_video_event,
            webxdc::webxdc_set_bounds,
            webxdc::webxdc_import_answer,
            my_yapps::my_yapps_list,
            my_yapps::my_yapps_add_file,
            my_yapps::my_yapps_save_instance,
            my_yapps::my_yapps_add_catalog,
            my_yapps::my_yapps_link_preview,
            my_yapps::my_yapps_link_add,
            my_yapps::my_yapps_update,
            my_yapps::my_yapps_remove,
            my_yapps::my_yapps_bundle,
            webxdc::webxdc_remove_instance,
            webxdc::storage_yapp_delete,
            webxdc::bridge_durability::webxdc_compact_room,
            webxdc::webxdc_status,
            webxdc::webxdc_instances,
            webxdc::my_yapp_sessions,
            webxdc::webxdc_manifest,
            webxdc::webxdc_icon,
            webxdc::reminders::webxdc_permissions,
            webxdc::reminders::webxdc_permission_answer,
            webxdc::reminders::yapp_notifications_setting,
            webxdc::reminders::yapp_notifications_set_enabled,
            webxdc::reminders::yapp_reminders_ack,
            webxdc::theme::webxdc_set_theme,
            webxdc::webxdc_send_instance,
            webxdc::webxdc_bundle_setup,
            webxdc::webxdc_channel_instance,
            webxdc::webxdc_send_channel_instance,
            webxdc::webxdc_app_room,
            webxdc::webxdc_set_channel_app,
            webxdc_catalog::webxdc_catalog_fetch,
            community_catalog::community_catalog,
            community_catalog::community_check_relay,
            community_catalog::community_check_mailbox,
            sticker_catalog::sticker_catalog_fetch,
            sticker_catalog::sticker_catalog_cover,
            sticker_catalog::sticker_catalog_install,
            #[cfg(feature = "runtime-e2e")]
            webxdc::webxdc_e2e_forget_instance,
            #[cfg(feature = "runtime-e2e")]
            webxdc::webxdc_e2e_open_hostile,
            #[cfg(feature = "runtime-e2e")]
            webxdc::webxdc_e2e_deliver_update,
            #[cfg(feature = "runtime-e2e")]
            webxdc::webxdc_e2e_updates,
            #[cfg(feature = "runtime-e2e")]
            webxdc::webxdc_e2e_probe_snapshot,
            #[cfg(feature = "runtime-e2e")]
            webxdc::webxdc_e2e_probe_proxy,
            #[cfg(feature = "runtime-e2e")]
            webxdc::webxdc_e2e_native_windows,
            #[cfg(feature = "runtime-e2e")]
            webxdc::webxdc_e2e_write_report,
            commands::get_app_snapshot,
            state::mirror_spaces::scoped_mirror_spaces,
            state::mirror_spaces::scoped_set_mirror_space,
            state::mirror_spaces::scoped_set_mirror_limit,
            state::space_wake::scoped_set_space_wake_waker,
            state::space_wake::scoped_space_wake_wakers,
            sync_status_commands::sync_status,
            commands::get_account_sync_diagnostic,
            commands::get_dm_history_sync_status,
            commands::get_network_diagnostic,
            app_health_commands::get_app_health,
            storage_compaction_commands::storage_compaction_status,
            storage_compaction_commands::request_storage_compaction,
            commands::get_connected_peers,
            commands::create_account,
            commands::resume_account_backup,
            commands::confirm_account_backup,
            commands::import_account,
            commands::abandon_account_restore,
            commands::start_account_restore_empty,
            commands::enable_device_admin,
            commands::recovery_words_available,
            commands::reveal_recovery_words,
            clipboard_text::clipboard_read_text,
            recovery_clipboard::recovery_clipboard_copy,
            secret_capture::recovery_words_capture,
            commands::start_device_pairing,
            commands::resume_device_pairing,
            commands::cancel_device_pairing,
            commands::local_device_default_name,
            commands::rename_local_device,
            commands::approve_pairing,
            commands::answer_pairing_words,
            commands::cancel_pairing_approval,
            commands::cancel_pairing_code,
            commands::show_pairing_code,
            commands::start_device_pairing_from_code,
            commands::prepare_friend_invite,
            commands::request_friend,
            commands::accept_contact,
            commands::send_packet,
            commands::pick_space_attachments,
            commands::discard_space_attachment_selection,
            commands::remove_space_attachment_selection_file,
            commands::get_conversation_page,
            commands::get_dm_summary_pages,
            commands::get_conversation_page_around,
            commands::get_conversation_placeholders,
            commands::send_direct_message,
            commands::dm_send_gif,
            commands::dm_send_sticker,
            commands::dm_sticker_bytes,
            commands::pending_sends_put,
            commands::pending_sends_list,
            commands::pending_sends_mark,
            commands::pending_sends_discard,
            commands::edit_direct_message,
            commands::react_to_direct_message,
            commands::send_direct_poll,
            commands::direct_poll_voters,
            commands::set_direct_poll_vote,
            commands::end_direct_poll,
            commands::pin_direct_message,
            commands::pinned_direct_messages,
            commands::send_dm_typing,
            commands::send_dm_poke,
            commands::dm_poke_state,
            commands::dm_poke_settings,
            commands::set_poke_receive,
            commands::set_dm_poke_muted,
            commands::swarm_poke_forced,
            commands::swarm_poke_flood,
            commands::swarm_poke_stats,
            commands::message_clock_notice,
            commands::delete_direct_message,
            commands::mark_conversation_read,
            commands::clear_conversation_history,
            commands::get_recent_activity,
            commands::get_message_deliveries,
            commands::get_content_resource_settings,
            commands::remove_download,
            commands::content_cache_usage,
            commands::clear_content_cache,
            commands::preview_content_resource_settings,
            commands::current_device_revocation,
            commands::update_content_resource_settings,
            commands::storage_snapshot,
            commands::storage_delete,
            commands::storage_unshare,
            commands::storage_prune,
            commands::answer_yapp_storage_quota,
            commands::get_activity_page,
            commands::retry_delivery,
            commands::cancel_delivery,
            commands::revoke_device,
            commands::count_device_messages,
            commands::delete_device_messages,
            commands::remove_devices,
            commands::restore_device_review,
            commands::keep_unused_device,
            commands::restore_backup_search,
            commands::skip_restore_backup_search,
            commands::note_restore_attempt,
            commands::restore_answered_friends,
            commands::decide_restore_answered_friends,
            commands::confirm_restore_backup,
            commands::ask_friend_for_restore_backup,
            commands::merge_friend_backup,
            commands::decline_friend_backup,
            commands::restore_backup_available,
            commands::ignore_contact,
            commands::remove_ignored_request,
            commands::block_contact,
            commands::unblock_contact,
            commands::remove_friend,
            commands::update_profile,
            commands::profile_avatar,
            app_lock_commands::app_password_status,
            app_lock_commands::app_password_set,
            app_lock_commands::app_password_remove,
            app_lock_commands::app_unlock,
            app_lock_commands::app_lock,
                chat_lock_commands::chat_lock_status,
                chat_lock_commands::chat_lock_touch,
                chat_lock_commands::chat_lock_open,
                chat_lock_commands::chat_lock_open_with_code,
                chat_lock_commands::chat_lock_close,
                chat_lock_commands::chat_lock_set,
                chat_lock_commands::chat_lock_set_code,
                chat_lock_commands::chat_lock_set_entry_hidden,
                chat_lock_commands::chat_lock_reset_code,
            app_lock_commands::lock_indicators,
            deadhand_commands::deadhand_status,
            deadhand_commands::deadhand_set_panic,
            deadhand_commands::deadhand_set_duress,
            deadhand_commands::deadhand_set_inactivity,
            deadhand_commands::deadhand_panic,
            app_icon_commands::set_app_icon,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            window_lifecycle::reveal_main_window,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            window_lifecycle::summon_main_window,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            window_lifecycle::set_main_window_background,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            window_lifecycle::set_tray_locale,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            window_lifecycle::quit_app,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            system_notification::show_system_notification,
            notification_gate_log::log_notification_gate,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            system_notification::clear_system_notifications,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            save_file_commands::save_logs,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            save_file_commands::export_logs,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            android_logs::export_logs,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            android_logs::save_logs,
            log_archive::diagnostics_archive,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            save_file_commands::save_space_template,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            save_file_commands::save_sticker_pack,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            save_file_commands::save_recovery_words,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            save_file_commands::export_account_backup,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            save_file_commands::import_account_backup,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            save_file_commands::stage_restore_account_backup,
            // Android picks through the system document picker (`save_file_commands_android.rs`).
            #[cfg(any(target_os = "android", target_os = "ios"))]
            save_file_commands::android::save_space_template,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            save_file_commands::android::save_sticker_pack,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            save_file_commands::android::save_recovery_words,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            save_file_commands::android::export_account_backup,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            save_file_commands::android::import_account_backup,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            save_file_commands::android::stage_restore_account_backup,
            save_file_commands::resolve_restore_account_backup_selection,
            account_backup_commands::resume_account_backup_import,
            account_backup_commands::finish_account_backup_import,
            account_backup_commands::account_backup_status,
            account_backup_commands::set_backup_buddies,
            account_backup_commands::back_up_to_buddies,
            account_backup_commands::persist_backup_preferences,
            account_backup_commands::set_backup_friends_enabled,
            group_commands::scoped_group_approvals,
            group_commands::scoped_approve_group_request,
            group_commands::scoped_create_group_link,
            group_commands::scoped_groups_page,
            group_commands::scoped_deny_group_request,
            group_commands::scoped_join_group_call,
            group_commands::scoped_group_action,
            group_commands::scoped_group_invite,
            group_commands::scoped_group_settings,
            group_commands::scoped_list_groups,
            group_commands::scoped_group_info,
            group_commands::scoped_create_group,
            group_commands::scoped_update_group_info,
            group_commands::scoped_group_call,
            group_commands::scoped_decline_group_call,
            group_commands::scoped_group_call_attention,
            scoped_commands::scoped_list_spaces,
            scoped_commands::scoped_retry_syncing_space,
            scoped_commands::scoped_remove_syncing_space,
            scoped_commands::scoped_spaces_dashboard,
            scoped_commands::scoped_create_space,
            discord_template_commands::discord_template_preview,
            discord_template_commands::discord_template_create,
            space_template_commands::space_template_link_fetch,
            space_template_commands::scoped_create_space_from_template_plan,
            scoped_commands::scoped_space_channels,
            scoped_commands::scoped_create_channel,
            scoped_commands::scoped_channel_messages,
            scoped_commands::scoped_channel_messages_around,
            scoped_commands::scoped_send_message,
            scoped_commands::scoped_send_gif,
            scoped_expressions_commands::scoped_send_sticker,
            scoped_expressions_commands::scoped_sticker_bytes,
            scoped_expressions_commands::scoped_expressions_list,
            scoped_expressions_commands::scoped_expressions_item_bytes,
            scoped_expressions_commands::scoped_expressions_add,
            scoped_expressions_commands::scoped_expressions_remove,
            scoped_expressions_commands::scoped_giphy_rating,
            scoped_expressions_commands::scoped_giphy_rating_set,
            scoped_expressions_commands::expressions_store_sticker,
            scoped_expressions_commands::sticker_pack_copy,
            scoped_expressions_commands::sticker_pack_copy_cancel,
            scoped_expressions_commands::sticker_pack_copy_progress,
            scoped_expressions_commands::sticker_pack_forget,
            scoped_expressions_commands::sticker_pack_file_open,
            scoped_expressions_commands::sticker_pack_file_sticker,
            scoped_expressions_commands::sticker_pack_file_close,
            scoped_expressions_commands::sticker_pack_link_preview,
            scoped_expressions_commands::sticker_pack_link_sticker,
            scoped_expressions_commands::sticker_pack_preview,
            scoped_expressions_commands::sticker_pack_publish,
            scoped_expressions_commands::sticker_pack_unpublish,
            scoped_expressions_commands::expressions_delete,
            scoped_expressions_commands::expressions_sticker_bytes,
            scoped_commands::scoped_edit_message,
            scoped_commands::scoped_delete_message,
            scoped_commands::scoped_mark_channel_read,
            scoped_commands::scoped_mark_space_read,
            scoped_commands::scoped_channel_read_marker,
            scoped_commands::scoped_space_members_page,
            scoped_commands::scoped_space_members_by_id,
            scoped_commands::scoped_shared_spaces,
            scoped_commands::scoped_search_space_members,
            scoped_commands::scoped_request_member_cards,
            scoped_commands::scoped_member_photo,
            scoped_commands::scoped_bot_commands,
            scoped_commands::scoped_send_bot_command,
            scoped_commands::scoped_press_bot_component,
            scoped_commands::scoped_set_on_screen,
            state::scoped_session_priority::scoped_update_session_priorities,
            scoped_commands::scoped_create_invite_link,
            scoped_commands::scoped_cancel_invite,
            scoped_commands::scoped_targeted_invites,
            scoped_commands::scoped_redeem_invite_link,
            scoped_commands::scoped_set_reaction,
            scoped_commands::scoped_create_poll,
            scoped_commands::scoped_set_poll_vote,
            scoped_commands::scoped_poll_voters,
            scoped_commands::scoped_end_poll,
            scoped_commands::scoped_message_reactors,
            scoped_commands::scoped_pin_message,
            scoped_commands::scoped_channel_threads,
            scoped_commands::scoped_create_thread,
            scoped_commands::scoped_forum_tags,
            scoped_commands::scoped_mark_thread_read,
            scoped_commands::scoped_set_forum_tags,
            scoped_commands::scoped_set_thread_following,
            scoped_commands::scoped_set_thread_hidden_for_me,
            scoped_commands::scoped_sidebar_threads,
            scoped_commands::scoped_start_thread,
            scoped_commands::scoped_thread_messages,
            scoped_commands::scoped_thread_summary,
            scoped_commands::scoped_update_thread,
            scoped_commands::scoped_unpin_message,
            scoped_commands::scoped_pinned_messages,
            scoped_commands::scoped_space_presence,
            scoped_commands::contact_presence,
            scoped_commands::scoped_set_typing,
            scoped_commands::scoped_channel_typers,
            scoped_commands::get_presence_settings,
            scoped_commands::set_presence_settings,
            activity_commands::get_activity_settings,
            activity_commands::set_activity_settings,
            activity_commands::activity_status,
            activity_commands::activity_status_tick,
            activity_commands::activity_status_stop,
            activity_commands::activity_catalog,
            scoped_commands::get_receipt_settings,
            scoped_commands::set_receipt_settings,
            scoped_settings_commands::scoped_create_category,
            scoped_settings_commands::scoped_rename_category,
            scoped_settings_commands::scoped_archive_category,
            scoped_settings_commands::scoped_move_channel,
            scoped_settings_commands::scoped_move_channel_and_sync,
            scoped_settings_commands::scoped_update_channel,
            scoped_settings_commands::scoped_set_channel_chat,
            scoped_settings_commands::scoped_delete_channel,
            scoped_settings_commands::scoped_rename_space,
            scoped_settings_commands::scoped_space_relays,
            scoped_settings_commands::scoped_space_relay_status,
            scoped_settings_commands::scoped_set_space_relays,
            scoped_settings_commands::scoped_set_space_relay_trust,
            scoped_settings_commands::scoped_delete_space,
            scoped_settings_commands::scoped_search_messages,
            scoped_settings_commands::scoped_set_space_avatar,
            scoped_settings_commands::scoped_clear_space_avatar,
            scoped_settings_commands::scoped_space_avatar_image,
            scoped_settings_commands::scoped_fetch_space_avatar,
            scoped_settings_commands::scoped_set_space_banner,
            scoped_settings_commands::scoped_clear_space_banner,
            scoped_settings_commands::scoped_space_banner_image,
            scoped_settings_commands::scoped_fetch_space_banner,
            scoped_settings_commands::scoped_set_channel_cover,
            scoped_settings_commands::scoped_clear_channel_cover,
            scoped_settings_commands::scoped_channel_cover_image,
            scoped_settings_commands::scoped_fetch_channel_cover,
            scoped_settings_commands::scoped_join_policy,
            scoped_settings_commands::scoped_set_join_policy,
            scoped_settings_commands::scoped_history_policy,
            scoped_settings_commands::scoped_set_history_policy,
            scoped_settings_commands::scoped_choose_join_history,
            scoped_settings_commands::scoped_create_join_link,
            scoped_settings_commands::scoped_join_link_text,
            scoped_settings_commands::scoped_join_links,
            scoped_settings_commands::scoped_join_guard,
            scoped_settings_commands::scoped_revoke_join_link,
            scoped_settings_commands::scoped_redeem_join_link,
            scoped_settings_commands::scoped_pending_join_requests,
            scoped_settings_commands::scoped_join_request_counts,
            scoped_settings_commands::scoped_pending_joins,
            scoped_settings_commands::scoped_cancel_pending_join,
            scoped_settings_commands::scoped_approve_join_request,
            scoped_settings_commands::scoped_deny_join_request,
            scoped_attachment_commands::scoped_send_attachments,
            scoped_attachment_commands::scoped_fetch_attachment,
            scoped_attachment_commands::scoped_cancel_attachment_wait,
            scoped_attachment_commands::scoped_retry_attachment_wait,
            scoped_attachment_commands::scoped_cancel_attachment_fetch,
            scoped_attachment_commands::scoped_export_attachment,
            scoped_attachment_commands::scoped_preview_attachment,
            attachment_thumbnail_commands::attachment_selection_thumbnail,
            attachment_thumbnail_commands::attachment_selection_video_source,
            attachment_thumbnail_commands::attachment_stored_thumbnail,
            attachment_image_preview_commands::attachment_selection_image_preview,
            attachment_image_preview_commands::attachment_selection_unstrippable,
            attachment_image_preview_commands::attachment_stored_image_preview,
            attachment_safety_commands::attachment_content_safety,
            attachment_safety_commands::attachment_reveal_saved,
            scoped_moderation_commands::scoped_kick_member,
            scoped_moderation_commands::scoped_void_loss,
            scoped_moderation_commands::scoped_purge_member,
            scoped_moderation_commands::scoped_purge_preview,
            scoped_moderation_commands::scoped_prune_content,
            scoped_moderation_commands::scoped_prune_preview,
            scoped_moderation_commands::scoped_set_slow_mode,
            scoped_moderation_commands::scoped_set_new_member_wait,
            scoped_moderation_commands::scoped_time_out_member,
            scoped_moderation_commands::scoped_set_join_guard,
            scoped_onboarding_commands::scoped_space_onboarding,
            scoped_onboarding_commands::scoped_set_space_onboarding,
            scoped_onboarding_commands::scoped_accept_space_onboarding,
            scoped_moderation_commands::scoped_mass_deny,
            scoped_moderation_commands::scoped_recent_joins,
            scoped_moderation_commands::scoped_send_pacing,
            scoped_moderation_commands::scoped_ban_member,
            scoped_moderation_commands::scoped_unban_member,
            scoped_moderation_commands::scoped_leave_space,
            scoped_moderation_commands::scoped_space_moderation,
            scoped_moderation_commands::scoped_space_bans,
            scoped_moderation_commands::scoped_moderation_log,
            reporting_commands::submit_private_report,
            reporting_commands::private_reports,
            reporting_commands::report_delivery_status,
            reporting_commands::private_report_facts,
            reporting_commands::resolve_private_report,
            scoped_automod_commands::scoped_automod,
            scoped_automod_commands::scoped_set_automod,
            scoped_word_filter_commands::scoped_word_filter,
            scoped_word_filter_commands::scoped_set_word_filter,
            scoped_word_filter_commands::scoped_held_messages,
            scoped_word_filter_commands::scoped_approve_message,
            scoped_word_filter_commands::scoped_check_outgoing_text,
            scoped_role_commands::scoped_space_roles,
            scoped_role_commands::scoped_define_role,
            scoped_role_commands::scoped_update_role,
            scoped_role_commands::scoped_delete_role,
            scoped_role_commands::scoped_assign_role,
            scoped_role_commands::scoped_unassign_role,
            scoped_role_commands::scoped_appoint_admin,
            scoped_role_commands::scoped_remove_admin,
            scoped_role_commands::scoped_offer_ownership,
            scoped_role_commands::scoped_accept_ownership,
            scoped_role_commands::scoped_close_ownership_offer,
            scoped_channel_access_commands::scoped_channel_access,
            scoped_channel_access_commands::scoped_grant_channel_access,
            scoped_channel_access_commands::scoped_revoke_channel_access,
            scoped_channel_access_commands::scoped_replace_channel_access,
            scoped_channel_permission_commands::scoped_channel_permissions,
            scoped_channel_permission_commands::scoped_set_channel_permission_override,
            scoped_channel_permission_commands::scoped_category_permissions,
            scoped_channel_permission_commands::scoped_set_category_permission_override,
            scoped_channel_permission_commands::scoped_sync_channel_permissions,
            scoped_channel_permission_commands::scoped_keep_own_channel_permissions,
            scoped_voice_commands::scoped_voice_devices,
            scoped_voice_commands::voice_devices_changed,
            scoped_voice_commands::scoped_voice_select_devices,
            scoped_voice_commands::scoped_voice_join,
            scoped_voice_commands::scoped_voice_leave,
            scoped_voice_commands::scoped_voice_set_flags,
            scoped_voice_commands::scoped_voice_set_push_to_talk,
            scoped_voice_commands::scoped_voice_set_transmit,
            scoped_voice_commands::scoped_voice_state,
            scoped_voice_commands::scoped_voice_participants,
            scoped_voice_commands::scoped_voice_speakers,
            scoped_voice_commands::scoped_voice_try_another_route,
            scoped_voice_commands::scoped_voice_set_noise_suppression,
            scoped_voice_commands::scoped_voice_set_system_echo,
            scoped_voice_commands::scoped_voice_set_input_sensitivity,
            scoped_voice_commands::scoped_voice_mic_test,
            scoped_voice_commands::scoped_voice_peer_volumes,
            scoped_voice_commands::scoped_voice_set_peer_volume,
            soundboard_commands::soundboard_default_pack,
            soundboard_commands::scoped_space_sounds,
            soundboard_commands::scoped_add_space_sound,
            soundboard_commands::scoped_update_space_sound,
            soundboard_commands::scoped_remove_space_sound,
            soundboard_commands::scoped_fetch_space_sound,
            soundboard_commands::scoped_space_personal_sounds,
            soundboard_commands::scoped_set_space_personal_sounds,
            soundboard_commands::personal_sounds,
            soundboard_commands::add_personal_sound,
            soundboard_commands::update_personal_sound,
            soundboard_commands::remove_personal_sound,
            soundboard_commands::fetch_personal_sound,
            soundboard_commands::soundboard_settings,
            soundboard_commands::soundboard_set_settings,
            soundboard_commands::soundboard_favourites,
            soundboard_commands::soundboard_set_favourites,
            soundboard_commands::soundboard_play,
            soundboard_commands::soundboard_preview,
            soundboard_commands::soundboard_preview_source,
            soundboard_commands::soundboard_stop_preview,
            dm_call_commands::dm_call_start,
            dm_history_share_commands::dm_history_share_state,
            dm_history_share_commands::dm_history_share_ask,
            dm_history_share_commands::dm_history_share_cancel,
            dm_history_share_commands::dm_history_share_pending,
            dm_history_share_commands::dm_history_share_approve,
            dm_history_share_commands::dm_history_share_decline,
            dm_history_share_commands::dm_history_share_stop,
            dm_call_commands::dm_call_accept,
            dm_call_commands::dm_call_accept_permission,
            dm_call_commands::dm_call_decline,
            dm_call_commands::dm_call_hang_up,
            dm_call_commands::dm_call_set_flags,
            dm_call_commands::dm_call_state,
            dm_call_commands::dm_call_speakers,
            dm_call_commands::dm_call_log,
            screen_share_commands::screen_share_settings,
            screen_share_commands::screen_share_report_media_error,
            screen_share_commands::screen_share_set_help_relay,
            #[cfg(target_os = "windows")]
            screen_share_commands::screen_share_set_native_capture,
            screen_share_commands::screen_share_set_stream_volume,
            screen_share_commands::screen_share_state,
            screen_share_commands::screen_share_streamers,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            screen_share_commands::screen_share_arm_capture,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            screen_share_commands::screen_share_disarm_capture,
            // Phones send their camera through the same share.
            screen_share_commands::screen_share_start,
            screen_share_commands::screen_share_push_frames,
            screen_share_commands::screen_share_update,
            screen_share_commands::screen_share_stop,
            screen_share_commands::screen_share_open_frames,
            screen_share_commands::screen_share_subscribe,
            screen_share_commands::screen_share_set_subscription,
            screen_share_commands::screen_share_request_keyframe,
            screen_share_commands::screen_share_subscription_status,
            screen_share_commands::screen_share_ack_frames,
            screen_share_commands::screen_share_unsubscribe,
            screen_share_commands::screen_share_unsubscribe_all,
            screen_share_commands::screen_share_report_stats,
            screen_share_commands::screen_share_answer_draw,
            screen_share_commands::screen_share_revoke_draw,
            screen_share_commands::screen_share_request_draw,
            screen_share_commands::screen_share_send_stroke,
            #[cfg(desktop)]
            screen_share_commands::screen_share_control_prepare,
            screen_share_commands::screen_share_answer_control,
            screen_share_commands::screen_share_revoke_control,
            screen_share_commands::screen_share_stop_control,
            screen_share_commands::screen_share_request_control,
            screen_share_commands::screen_share_send_control_input,
            screen_share_commands::screen_share_release_control,
            bot_commands::bot_owner_issue_code,
            bot_commands::bot_owner_enter_code,
            bot_commands::bot_owner_bots,
            bot_commands::bot_owner_control,
            bot_commands::bot_owner_unpair,
            bot_commands::bot_owner_confirm,
            #[cfg(desktop)]
            local_bot_commands::local_bot_create,
            #[cfg(desktop)]
            local_bot_commands::local_bot_list,
            #[cfg(desktop)]
            local_bot_commands::local_bot_control,
            #[cfg(desktop)]
            local_bot_commands::local_bot_script_pick,
            #[cfg(desktop)]
            local_bot_commands::local_bot_install,
            #[cfg(desktop)]
            local_bot_commands::local_bot_owner_approve,
            #[cfg(desktop)]
            local_bot_commands::local_bot_pair_code,
            #[cfg(desktop)]
            local_bot_commands::local_bot_delete,
            #[cfg(desktop)]
            local_bot_commands::local_bot_mcp_status,
            #[cfg(desktop)]
            local_bot_commands::local_bot_mcp_enable,
            #[cfg(desktop)]
            local_bot_commands::local_bot_mcp_rotate,
            #[cfg(desktop)]
            local_bot_commands::local_bot_mcp_disable,
            #[cfg(desktop)]
            local_bot_commands::local_bot_mcp_set,
            #[cfg(desktop)]
            local_bot_commands::local_bot_mcp_folder_pick,
            #[cfg(desktop)]
            local_bot_commands::local_bot_mcp_directory,
            #[cfg(desktop)]
            local_bot_commands::local_bot_mcp_decide,
            #[cfg(desktop)]
            local_bot_commands::local_bot_mcp_audit,
            #[cfg(desktop)]
            local_bot_commands::ai_stop_everywhere,
            media_access::media_access_request,
            #[cfg(desktop)]
            screen_share_overlay::screen_share_overlay_show,
            #[cfg(desktop)]
            screen_share_overlay::screen_share_overlay_hide,
            #[cfg(desktop)]
            screen_share_overlay::screen_share_overlay_draw,
            #[cfg(desktop)]
            screen_share_overlay::screen_share_overlay_control,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            screen_share_native_commands::screen_share_start_native,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            screen_share_native_commands::screen_share_native_preview,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            screen_share_native_commands::screen_share_change_source_native,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            screen_share_native_commands::screen_share_cancel_pick_native,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            screen_share_native_commands::screen_share_update_native,
            #[cfg(target_os = "macos")]
            screen_share_native_commands::screen_share_open_capture_settings,
            #[cfg(target_os = "windows")]
            screen_share_native_commands::screen_share_native_sources,
            dm_attachment_commands::pick_dm_attachments,
            dm_attachment_commands::discard_dm_attachment_selection,
            dm_attachment_commands::remove_dm_attachment_selection_file,
            dm_attachment_commands::dm_send_attachments,
            dm_attachment_commands::dm_fetch_attachment,
            dm_attachment_commands::dm_cancel_attachment_fetch,
            dm_attachment_commands::dm_cancel_attachment_wait,
            dm_attachment_commands::set_dm_photo_downloads,
            dm_attachment_commands::attachment_download_progress,
            dm_attachment_commands::dm_export_attachment,
            dm_attachment_commands::dm_preview_attachment,
            dm_attachment_commands::dm_shared_content,
            dm_attachment_commands::scoped_shared_content,
            composer_attachment_commands::stage_pasted_attachment,
            composer_attachment_commands::add_dropped_space_attachments,
            #[cfg(feature = "runtime-e2e")]
            runtime_e2e::runtime_e2e_set_backup_path,
            #[cfg(feature = "runtime-e2e")]
            runtime_e2e::runtime_e2e_store_fingerprint,
            composer_attachment_commands::add_dropped_dm_attachments,
            composer_attachment_commands::stage_forwarded_attachment,
            mailbox_commands::mailbox_settings,
            mailbox_commands::check_mailbox_change,
            mailbox_commands::confirm_mailbox_change,
            mailbox_commands::set_mailbox_settings,
            mailbox_commands::test_mailbox,
            connection_privacy_commands::connection_privacy_get,
            connection_privacy_commands::connection_privacy_set,
            relay_commands::relay_settings,
            relay_commands::set_relay_settings,
            relay_commands::test_relay,
            server_link_commands::read_server_link,
            server_link_commands::apply_server_link,
            server_link_commands::use_default_server,
            short_code_commands::current_friend_short_code,
            short_code_commands::friend_short_code,
            short_code_commands::rotate_friend_short_code,
            short_code_commands::permanent_friend_code,
            short_code_commands::rotate_permanent_friend_code,
            short_code_commands::create_space_short_code,
            short_code_commands::space_join_link_code,
            short_code_commands::space_short_codes,
            short_code_commands::revoke_space_short_code,
            short_code_commands::rotate_space_short_code,
            short_code_commands::resolve_short_code,
            friend_request_settings_commands::friend_request_sources,
            friend_request_settings_commands::set_friend_request_sources,
            friend_safety_commands::friend_safety_words,
            friend_safety_commands::set_friend_safety_verified,
            short_code_commands::request_friend_by_code,
            short_code_commands::request_friend_from_space,
            short_code_commands::bot_add_preview,
            short_code_commands::bot_add_request,
            short_code_commands::join_space_by_code,
            link_preview_commands::scoped_preview_join,
            link_preview_commands::link_previews_get,
            link_preview_commands::link_previews_set,
            link_video_window::link_video_public_host,
            link_video_window::link_video_wrapper_available
            ],
        ))));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder
        // The files the operating system drops on the window are the only paths a drop may add to
        // a message's files (`state/composer_attachments.rs`): the page cannot name others.
        .on_window_event(|window, event| {
            let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event
            else {
                return;
            };
            if let Some(state) = crate::account_host::current(window.app_handle()) {
                state.grant_dropped_paths(paths);
            }
        });
    let app = builder
        .build(context)
        .expect("desktop runtime build failed");
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(startup_guard) = startup_guard {
        app.manage(startup_guard);
    }
    app.run(|app, event| {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let ready = matches!(&event, tauri::RunEvent::Ready);
        window_lifecycle::handle_run_event(app, event);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if ready {
            single_instance::release_startup_guard(app);
            // Windows cannot move the folder while its startup lock is held.
            spawn_startup_open(app.clone());
        }
    });
}

#[cfg(feature = "gui")]
fn spawn_startup_open(app: tauri::AppHandle) {
    crash_capture::spawn_logged(async move {
        let startup = app.state::<startup_recovery::DesktopStartup>();
        let _busy = startup.busy.lock().await;
        let host = app.state::<account_host::AccountHost>();
        let _swap = host.swap.lock().await;
        let now = hub_core::time::unix_now_ms_saturating();
        match host.prepare_startup(now).await {
            Ok(Some(slot)) => {
                startup.begin_open(host.slot_dir(&slot));
                match startup.open().await {
                    Ok(state) => host.finish_startup_open(&startup, &slot, state, &app).await,
                    Err(failure) => {
                        let host = app.state::<account_host::AccountHost>();
                        host.fail(Some(slot.clone()), failure);
                        host.record_failure(&slot, failure);
                    }
                }
            }
            Ok(None) => {
                // No account is opened: the page starts on the startup picker, and every
                // eligible ready slot starts its light runtime.
                startup.set_failure(None);
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                account_host::spawn_inactive_reconcile(&app);
            }
            Err(failure) => {
                // A root failure moves the root itself on Start fresh, which is the directory
                // setup gave the startup record.
                startup.set_failure(Some(failure));
                app.state::<account_host::AccountHost>().fail(None, failure);
            }
        }
        #[cfg(target_os = "ios")]
        app.manage(startup_notice_commands::StartupStoreNoticeState::new(
            startup
                .backup_exclusion_failed()
                .then(startup_notice_commands::StartupStoreNotice::ios_backup_exclusion_failed),
        ));
        // Failure is retained too: the same Retry/Start-fresh screen handles it.
        startup.initial_open_done.send_replace(true);
    });
}

#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn hub_ios_web_content_terminated(attempt: u32) {
    tracing::warn!(
        attempt,
        "iOS web content process terminated; recovering the UI"
    );
}

#[cfg(target_os = "ios")]
fn install_ios_native_bridge(app: &mut tauri::App) {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let Some(hooks) = IOS_NATIVE_HOOKS.get() else {
        tracing::error!("iOS native hooks were not registered before startup");
        return;
    };
    let Some(window) = app.get_webview_window("main") else {
        tracing::error!("iOS main webview is unavailable for native bridge installation");
        return;
    };
    let Ok(cache_root) = app.path().app_cache_dir() else {
        tracing::error!("iOS app cache directory is unavailable for native file actions");
        return;
    };
    let Ok(cache_root) = CString::new(cache_root.as_os_str().as_bytes()) else {
        tracing::error!("iOS app cache directory path is invalid");
        return;
    };
    if let Err(error) = window.with_webview(move |webview| unsafe {
        (hooks.install)(webview.inner(), cache_root.as_ptr());
    }) {
        tracing::error!(%error, "iOS native bridge installation failed");
    }
}

#[cfg(target_os = "ios")]
fn install_ios_deep_links(app: &mut tauri::App) {
    use tauri_plugin_deep_link::DeepLinkExt;

    app.deep_link().on_open_url(|event| {
        for url in event.urls() {
            forward_ios_open_url(url.as_str());
        }
    });
    match app.deep_link().get_current() {
        Ok(Some(urls)) => {
            for url in urls {
                forward_ios_open_url(url.as_str());
            }
        }
        Ok(None) => {}
        Err(error) => tracing::error!(%error, "iOS initial deep link could not be read"),
    }
}

#[cfg(target_os = "ios")]
fn forward_ios_open_url(url: &str) {
    use std::ffi::CString;

    if let (Some(hooks), Ok(url)) = (IOS_NATIVE_HOOKS.get(), CString::new(url)) {
        unsafe { (hooks.open_url)(url.as_ptr()) };
    }
}

/// A deb or rpm install registers the `yappers` scheme through its desktop
/// entry; an AppImage has none, so it registers its current path at startup.
/// A failed registration costs only deep links, never startup.
#[cfg(feature = "gui")]
#[cfg(target_os = "linux")]
fn register_appimage_deep_links(app: &tauri::App) {
    use tauri_plugin_deep_link::DeepLinkExt;
    if app.env().appimage.is_none() {
        return;
    }
    if let Err(error) = app.deep_link().register_all() {
        eprintln!("Hub desktop deep link registration failed: {error}");
    }
}

/// Runs once per process, whichever open turned an account ready. Its entries look up the open
/// account at the moment they act and do nothing when there is none.
#[cfg(feature = "gui")]
fn start_app_services(app: &AppHandle) {
    heap_trim::start();
    // Android has no app-wide service that needs the handle.
    #[cfg(target_os = "android")]
    let _ = app;
    #[cfg(target_os = "ios")]
    ios_callkit::listen_app_lock(app);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    screen_share_commands::install_capture_guard(app);
}

/// Starts every task that serves the open account; [`account_host::AccountRuntime::start_services_once`]
/// runs it once per runtime.
#[cfg(feature = "gui")]
fn start_account_services(app: &AppHandle, runtime: &std::sync::Arc<account_host::AccountRuntime>) {
    let state = runtime.state();
    state.start_push_registration(app.clone(), runtime);
    invalidation::spawn(app.clone(), runtime);
    scoped_voice_commands::spawn_events(app.clone(), runtime);
    dm_call_commands::spawn_events(app.clone(), runtime);
    soundboard_commands::spawn_events(app.clone(), runtime);
    #[cfg(target_os = "ios")]
    ios_callkit::spawn(app.clone(), runtime);
    #[cfg(target_os = "android")]
    background_notify::spawn(runtime);
    reads_elsewhere::spawn(app.clone(), runtime);
    webxdc::reminders::spawn(app.clone(), runtime);
    relay_commands::spawn_events(app.clone(), runtime);
    community_catalog::spawn_background(runtime);
    relay_commands::spawn_last_resort_rebind(app.clone(), runtime);
    relay_commands::spawn_private_lan_rebind(app.clone(), runtime);
    typing_events::spawn_events(app.clone(), runtime);
    state::mirror_spaces::spawn_revocation_events(app.clone(), runtime);
    screen_share_commands::spawn_events(app.clone(), runtime);
    #[cfg(desktop)]
    screen_share_control::spawn_watch(app.clone(), runtime);
    window_lifecycle::spawn_dormancy_watch(app.clone(), runtime);
    deadhand_commands::install(app, runtime);
    spawn_restore_progress(app.clone(), runtime);
    spawn_network_start(app.clone(), runtime);
    spawn_content_storage_start(app.clone(), runtime);
    spawn_content_gc(app.clone(), runtime);
    spawn_backup_production(runtime);
    spawn_device_cleanup_resume(runtime);
    spawn_owed_poll_definitions(runtime);
    webxdc::spawn_outgoing(app.clone(), runtime);
    if let Ok(status) = state.app_lock_status() {
        mirror_privacy_cover(status.password_set());
    }
    // F10: a start that is already locked clears the notices a crash or kill of the previous
    // run left readable beside the locked app.
    #[cfg(desktop)]
    if state.app_ui_locked() {
        system_notification::retract_all(app);
    }
    content_signals::spawn(app, runtime);
}

/// Polls: sends the definitions this device's own DM poll messages still owe
/// after a quit or crash between the message and its definition.
#[cfg(feature = "gui")]
fn spawn_owed_poll_definitions(runtime: &std::sync::Arc<account_host::AccountRuntime>) {
    let state = std::sync::Arc::clone(runtime.state());
    runtime.spawn("owed-poll-definitions", async move {
        state.resume_owed_poll_definitions().await;
    });
}

/// L5: finishes a removed device's message cleanup a quit or crash left half done.
#[cfg(feature = "gui")]
fn spawn_device_cleanup_resume(runtime: &std::sync::Arc<account_host::AccountRuntime>) {
    let state = std::sync::Arc::clone(runtime.state());
    runtime.spawn("device-cleanup-resume", async move {
        state.resume_device_cleanups().await;
    });
}

/// P-ACCOUNT-BACKUP: produces the backup for trusted friends when the account's friends,
/// blocks, Spaces or profile change, when the webview's settings change, and at least daily.
/// A burst is coalesced into one production after a short quiet period, at most one runs at
/// a time, and productions are spaced by a minimum gap.
#[cfg(feature = "gui")]
fn spawn_backup_production(runtime: &std::sync::Arc<account_host::AccountRuntime>) {
    use tokio::sync::broadcast::error::RecvError;
    const QUIET: std::time::Duration = std::time::Duration::from_secs(30);
    const MIN_GAP: std::time::Duration = std::time::Duration::from_secs(10 * 60);
    let state = std::sync::Arc::clone(runtime.state());
    let mut invalidations = state.subscribe_state_invalidations();
    let wake = state.backup_production_wake();
    runtime.spawn("backup-production", async move {
        let mut daily = tokio::time::interval(state::BACKUP_PRODUCTION_INTERVAL);
        daily.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last: Option<tokio::time::Instant> = None;
        loop {
            tokio::select! {
                _ = daily.tick() => {}
                () = wake.notified() => {}
                received = invalidations.recv() => match received {
                    Ok(invalidation) if !invalidation.scopes.as_slice().iter().any(|scope| matches!(
                        scope,
                        hub_app::StateInvalidationScope::AccountProjection
                            | hub_app::StateInvalidationScope::SpaceList
                    )) => continue,
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                },
            }
            let quiet_until = tokio::time::Instant::now() + QUIET;
            let not_before = last.map_or(quiet_until, |last| (last + MIN_GAP).max(quiet_until));
            tokio::time::sleep_until(not_before).await;
            // What arrived meanwhile is part of this production.
            while invalidations.try_recv().is_ok() {}
            if state.produce_backup_for_buddies().await {
                last = Some(tokio::time::Instant::now());
            }
        }
    });
}

#[cfg(feature = "gui")]
fn spawn_network_start(app: AppHandle, runtime: &std::sync::Arc<account_host::AccountRuntime>) {
    let state = std::sync::Arc::clone(runtime.state());
    runtime.spawn("network-start", async move {
        state
            .keep_starting_network(|revision| commands::emit_revision(&app, &state, revision))
            .await;
    });
}

#[cfg(feature = "gui")]
fn spawn_restore_progress(app: AppHandle, runtime: &std::sync::Arc<account_host::AccountRuntime>) {
    let state = std::sync::Arc::clone(runtime.state());
    let mut progress = state.subscribe_restore_progress();
    runtime.spawn("restore-progress", async move {
        while progress.changed().await.is_ok() {
            let revision = *progress.borrow_and_update();
            if let Some(revision) = revision {
                commands::emit_revision(&app, &state, revision);
            }
        }
    });
}

/// Opens content storage, and keeps trying in the background while it does
/// not open (SW-22: the network runs without it meanwhile).
#[cfg(feature = "gui")]
fn spawn_content_storage_start(
    app: AppHandle,
    runtime: &std::sync::Arc<account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    runtime.spawn("content-storage-start", async move {
        state
            .keep_opening_content_storage(|revision| {
                commands::emit_revision(&app, &state, revision)
            })
            .await;
    });
}

#[cfg(feature = "gui")]
fn spawn_content_gc(app: AppHandle, runtime: &std::sync::Arc<account_host::AccountRuntime>) {
    let state = std::sync::Arc::clone(runtime.state());
    runtime.spawn("content-gc", async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(15 * 60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let state = &state;
        let app = &app;
        content_gc_loop(interval, CONTENT_GC_TIMING, |run| async move {
            let before = state.revision();
            let result = match run {
                ContentGcRun::Maintenance => state.run_content_gc_maintenance().await,
                ContentGcRun::Retry => state.retry_content_gc_collection().await,
            };
            let after = state.revision();
            if result.is_err() || after != before {
                commands::emit_revision(app, state, after);
            }
            result
        })
        .await;
    });
}

/// How long after a GC run whose collection gave way to content in use (a
/// serve, a transfer) the collection alone is tried again, and how many times
/// before the next regular maintenance (BE-02): a device that is always
/// serving still collects within minutes rather than never, for one bounded
/// collection pass per retry.
const CONTENT_GC_RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(60);
const CONTENT_GC_RETRIES: u32 = 3;
/// The pause before the next bounded collection pass after one that filled
/// its batch (pass-3 D2-04): a backlog drains within minutes rather than
/// eight files per maintenance, and content operations run in between.
const CONTENT_GC_CONTINUE_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

/// The GC loop's pauses before a collection run outside the regular
/// maintenance.
#[derive(Clone, Copy, Debug)]
struct ContentGcTiming {
    /// After a run whose collection gave way to content in use.
    retry_after: std::time::Duration,
    /// After a run whose collection filled its batch.
    continue_after: std::time::Duration,
}

const CONTENT_GC_TIMING: ContentGcTiming = ContentGcTiming {
    retry_after: CONTENT_GC_RETRY_AFTER,
    continue_after: CONTENT_GC_CONTINUE_AFTER,
};

/// What one GC loop run does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContentGcRun {
    /// The regular maintenance: claims, reconciliation, custody, collection.
    Maintenance,
    /// The collection alone, soon after a run whose collection gave way.
    Retry,
}

/// Runs `run` at every `interval` tick after the first. After a run whose
/// collection gave way to content in use it runs up to [`CONTENT_GC_RETRIES`]
/// collection retries `timing.retry_after` apart, until one does not give way;
/// after a run whose collection filled its batch it runs the collection again
/// `timing.continue_after` later, for as long as each fills its batch. The
/// next tick's maintenance replaces a pending retry or continuation.
async fn content_gc_loop<F, Fut>(
    mut interval: tokio::time::Interval,
    timing: ContentGcTiming,
    mut run: F,
) where
    F: FnMut(ContentGcRun) -> Fut,
    Fut: std::future::Future<
            Output = Result<state::ContentGcFollowUp, hub_app::ContentPinReconciliationError>,
        >,
{
    use state::ContentGcFollowUp;
    interval.tick().await;
    let mut retries = 0_u32;
    let mut backlog = false;
    loop {
        let soon = if backlog {
            Some(timing.continue_after)
        } else {
            (retries > 0).then_some(timing.retry_after)
        };
        let kind = match soon {
            None => {
                interval.tick().await;
                ContentGcRun::Maintenance
            }
            Some(after) => tokio::select! {
                _ = interval.tick() => ContentGcRun::Maintenance,
                () = tokio::time::sleep(after) => ContentGcRun::Retry,
            },
        };
        let follow_up = run(kind).await.unwrap_or(ContentGcFollowUp::Idle);
        backlog = follow_up == ContentGcFollowUp::Backlog;
        retries = match (follow_up, kind) {
            (ContentGcFollowUp::GaveWay, ContentGcRun::Retry) if retries > 0 => retries - 1,
            (ContentGcFollowUp::GaveWay, _) => CONTENT_GC_RETRIES,
            _ => 0,
        };
    }
}

/// Runs `work` on this thread, on a stack large enough to start any command: as large as the
/// runtime's workers have ([`install_async_runtime`]).
#[cfg(any(target_os = "ios", test))]
fn on_command_stack<T>(work: impl FnOnce() -> T) -> T {
    const COMMAND_STACK_BYTES: usize = 8 * 1024 * 1024;
    stacker::grow(COMMAND_STACK_BYTES, work)
}

// Android enters this callback on WebView's small JavaBridge stack. Move the
// owned invocation before either guard, argument extraction or the generated
// command dispatcher. Even async commands have a synchronous dispatch frame.
#[cfg(feature = "gui")]
fn dispatch_ipc<R: tauri::Runtime>(
    handler: impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        handler
    }
    // iOS calls this on the main thread, whose stack is 1 MiB: starting a command with a large
    // future took more (TestFlight 0.0.3 build 5). It stays on the main thread, where the
    // commands that use UIKit belong.
    #[cfg(target_os = "ios")]
    {
        move |invoke: tauri::ipc::Invoke<R>| on_command_stack(|| handler(invoke))
    }
    #[cfg(target_os = "android")]
    {
        let handler = std::sync::Arc::new(handler);
        move |invoke: tauri::ipc::Invoke<R>| {
            let handler = handler.clone();
            drop(tauri::async_runtime::spawn_blocking(move || {
                // We have already told Tauri we accepted this invocation.
                // Complete even an unknown command's promise exactly once.
                let resolver = invoke.resolver.clone();
                if !handler(invoke) {
                    resolver.reject("Unknown application command");
                }
            }));
            true
        }
    }
}

#[cfg(test)]
mod tests {
    /// A command whose future takes 2 MiB starts on a thread with the 1 MiB stack iOS gives the
    /// main thread.
    #[test]
    fn a_large_command_starts_on_a_small_main_thread_stack() {
        #[inline(never)]
        fn start(fill: u8) -> usize {
            let future = std::hint::black_box([fill; 2 * 1024 * 1024]);
            future.iter().filter(|byte| **byte == fill).count()
        }
        let started = std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| super::on_command_stack(|| start(7)))
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(started, 2 * 1024 * 1024);
    }

    /// F10: an account start that is already locked retracts the delivered notices, so a crash
    /// or kill of the previous run leaves none readable beside the locked app.
    #[test]
    fn a_locked_start_retracts_the_previous_runs_notices() {
        let source = include_str!("lib.rs").replace(
            "
", "
",
        );
        let (_, after) = source.split_once("fn start_account_services(").unwrap();
        let (account_services, _) = after
            .split_once(
                "
}
",
            )
            .unwrap();
        let (_, locked) = account_services
            .split_once("if state.app_ui_locked() {")
            .unwrap();
        let (locked, _) = locked.split_once("content_signals::spawn").unwrap();
        assert!(locked.contains("system_notification::retract_all(app);"));
    }

    /// H3 (native-mobile review): CallKit follows each account's runtime, so a swap binds it
    /// to the new account; only the app-lock listener runs once per process.
    #[test]
    fn callkit_follows_each_account_not_only_the_first() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let (_, after_app) = source.split_once("fn start_app_services(").unwrap();
        let (app_services, after_account) =
            after_app.split_once("fn start_account_services(").unwrap();
        let (account_services, _) = after_account
            .split_once("fn spawn_device_cleanup_resume(")
            .unwrap();
        assert!(app_services.contains("ios_callkit::listen_app_lock(app);"));
        assert!(!app_services.contains("ios_callkit::spawn"));
        assert!(account_services.contains("ios_callkit::spawn(app.clone(), runtime);"));
    }

    /// H3/H4: the mobile store sits inside the app's own data folder, so its parent is a folder
    /// the app lists and writes: a wipe finds no foreign siblings and Start fresh can rename it.
    #[test]
    fn the_mobile_store_is_a_folder_inside_the_app_data_folder() {
        let app_data = tempfile::tempdir().unwrap();
        let store = super::mobile_store_dir(app_data.path());
        assert!(store.starts_with(app_data.path()));
        assert_ne!(store, app_data.path());
        std::fs::create_dir_all(&store).unwrap();
        let moved = store.with_file_name("yappers.moved-1790000000");
        std::fs::rename(&store, &moved).unwrap();
        assert!(moved.exists() && !store.exists());
    }

    /// R-1: a few async workers serve a chat client, never fewer than two, and the blocking
    /// pool stays at 64 for tasks that wait for the user.
    #[test]
    fn runtime_thread_limits_keep_between_two_workers_and_the_platform_cap() {
        assert_eq!(super::runtime_thread_limits(1), (2, 64));
        assert_eq!(super::runtime_thread_limits(4), (4, 64));
        assert_eq!(super::runtime_thread_limits(32), (6, 64));
    }

    /// Code review P5 #2: the exit work runs on a runtime worker, not on the calling thread.
    #[test]
    fn exit_work_runs_on_a_worker_and_its_result_comes_back() {
        let caller = std::thread::current().id();
        let ran_on = super::block_on_worker(async { std::thread::current().id() })
            .expect("the work finishes");
        assert_ne!(ran_on, caller);
    }

    #[tokio::test]
    async fn content_gc_continues_after_failed_maintenance() {
        let (send, mut receive) = tokio::sync::mpsc::channel(2);
        let mut count = 0;
        let task = tokio::spawn(super::content_gc_loop(
            tokio::time::interval(std::time::Duration::from_millis(1)),
            super::ContentGcTiming {
                retry_after: std::time::Duration::from_secs(3_600),
                continue_after: std::time::Duration::from_secs(3_600),
            },
            move |_| {
                let send = send.clone();
                count += 1;
                let attempt = count;
                async move {
                    let _ = send.send(attempt).await;
                    if attempt == 1 {
                        Err(hub_app::ContentPinReconciliationError::ClockUnavailable)
                    } else {
                        Ok(crate::state::ContentGcFollowUp::Idle)
                    }
                }
            },
        ));
        let observed = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            assert_eq!(receive.recv().await, Some(1));
            assert_eq!(receive.recv().await, Some(2));
        })
        .await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        observed.expect("GC stopped after the first error");
    }

    /// The kinds of the first `count` GC loop runs when a run asks for what `follow_up` says
    /// (BE-02).
    async fn gc_loop_runs(
        count: usize,
        follow_up: fn(super::ContentGcRun, usize) -> crate::state::ContentGcFollowUp,
    ) -> Vec<super::ContentGcRun> {
        let (send, mut receive) = tokio::sync::mpsc::channel(count);
        let mut runs = 0;
        let task = tokio::spawn(super::content_gc_loop(
            tokio::time::interval(std::time::Duration::from_secs(1)),
            super::ContentGcTiming {
                retry_after: std::time::Duration::from_millis(1),
                continue_after: std::time::Duration::from_millis(1),
            },
            move |kind| {
                let send = send.clone();
                runs += 1;
                let follow_up = follow_up(kind, runs);
                async move {
                    let _ = send.send(kind).await;
                    Ok(follow_up)
                }
            },
        ));
        let mut kinds = Vec::new();
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while kinds.len() < count {
                kinds.push(receive.recv().await.unwrap());
            }
        })
        .await
        .expect("the GC loop ran");
        task.abort();
        kinds
    }

    #[tokio::test]
    async fn content_gc_retries_a_collection_that_gave_way_a_bounded_number_of_times() {
        use super::ContentGcRun::{Maintenance, Retry};
        use crate::state::ContentGcFollowUp::{GaveWay, Idle};
        assert_eq!(
            gc_loop_runs(5, |_, _| GaveWay).await,
            vec![Maintenance, Retry, Retry, Retry, Maintenance]
        );
        assert_eq!(
            gc_loop_runs(3, |kind, _| if kind == Maintenance {
                GaveWay
            } else {
                Idle
            })
            .await,
            vec![Maintenance, Retry, Maintenance]
        );
        assert_eq!(
            gc_loop_runs(2, |_, _| Idle).await,
            vec![Maintenance, Maintenance]
        );
    }

    /// Pass-3 D2-04: a collection that filled its batch continues, one bounded pass at a time,
    /// past the retry budget and before the next maintenance, until a pass leaves no backlog; a
    /// pass that then gives way still gets its retries.
    #[tokio::test]
    async fn content_gc_continues_a_backlog_until_a_pass_does_not_fill_its_batch() {
        use super::ContentGcRun::{Maintenance, Retry};
        use crate::state::ContentGcFollowUp::{Backlog, GaveWay, Idle};
        assert_eq!(
            gc_loop_runs(7, |_, run| if run <= 5 { Backlog } else { Idle }).await,
            vec![Maintenance, Retry, Retry, Retry, Retry, Retry, Maintenance]
        );
        assert_eq!(
            gc_loop_runs(6, |_, run| match run {
                1 => Backlog,
                2 => GaveWay,
                _ => Idle,
            })
            .await,
            vec![
                Maintenance,
                Retry,
                Retry,
                Maintenance,
                Maintenance,
                Maintenance
            ]
        );
    }
}
