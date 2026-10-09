#[cfg(target_os = "android")]
mod android_audio;
#[cfg(target_os = "android")]
mod android_vault;
#[cfg(target_os = "ios")]
mod ios_audio;
mod app_health_commands;
mod app_lock_commands;
mod attachment_image_preview_commands;
mod attachment_safety_commands;
mod attachment_thumbnail_commands;
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
))]
pub mod audio;
mod commands;
mod composer_attachment_commands;
mod content_signals;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod data_migration;
mod deadhand_commands;
mod dm_attachment_commands;
mod dm_call_commands;
#[cfg(windows)]
mod installer_splash;
mod invalidation;
mod latency_trace;
mod link_image;
mod link_metadata;
mod link_preview_commands;
mod link_video_window;
mod log_capture;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod log_redaction;
mod mailbox_commands;
mod mobile_audio_commands;
mod network;
mod projection;
mod received_file_safety;
mod relay_commands;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod save_file_commands;
mod scoped_attachment_commands;
mod scoped_channel_access_commands;
mod scoped_commands;
mod scoped_moderation_commands;
mod scoped_role_commands;
mod scoped_settings_commands;
mod scoped_voice_commands;
mod scoped_word_filter_commands;
mod screen_share_commands;
#[cfg(target_os = "macos")]
mod screen_share_native_commands;
mod short_code_commands;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod single_instance;
mod startup_notice_commands;
mod startup_recovery;
mod state;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod system_notification;
mod typing_events;
mod voice_audio;
#[cfg(any(target_os = "android", test))]
mod voice_idle;
#[cfg(any(target_os = "android", target_os = "ios"))]
#[path = "mobile_lifecycle.rs"]
mod window_lifecycle;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod window_lifecycle;
mod windows_startup;

use tauri::{AppHandle, Manager};

#[cfg(target_os = "ios")]
struct IosNativeHooks {
    install: unsafe extern "C" fn(*mut std::ffi::c_void, *const std::ffi::c_char),
    open_url: unsafe extern "C" fn(*const std::ffi::c_char),
    exclude_from_backup: unsafe extern "C" fn(*const std::ffi::c_char) -> bool,
}

#[cfg(target_os = "ios")]
static IOS_NATIVE_HOOKS: std::sync::OnceLock<IosNativeHooks> = std::sync::OnceLock::new();

/// Xcode's entry point supplies Swift functions before starting the Rust app.
#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn hub_ios_register_native_hooks(
    install: unsafe extern "C" fn(*mut std::ffi::c_void, *const std::ffi::c_char),
    open_url: unsafe extern "C" fn(*const std::ffi::c_char),
    exclude_from_backup: unsafe extern "C" fn(*const std::ffi::c_char) -> bool,
) {
    let _ = IOS_NATIVE_HOOKS.set(IosNativeHooks {
        install,
        open_url,
        exclude_from_backup,
    });
}

#[cfg(target_os = "ios")]
pub(crate) fn ios_exclude_from_backup(path: *const std::ffi::c_char) -> bool {
    IOS_NATIVE_HOOKS
        .get()
        .is_some_and(|hooks| unsafe { (hooks.exclude_from_backup)(path) })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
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
    // A data folder that cannot be prepared (no permission, a full disk) still opens the window:
    // the store open below meets the same failure and the startup error screen names it.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let mut startup_guard = single_instance::prepare_context(&mut context)
        .inspect_err(|error| tracing::error!(%error, "desktop data folder could not be prepared"))
        .ok();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let startup_data_dir = startup_guard
        .as_ref()
        .map(|guard| guard.data_dir().to_path_buf())
        .or_else(data_migration::fallback_store_path);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let startup_migration = startup_guard
        .as_mut()
        .and_then(|guard| guard.migration.take());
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
    let builder = tauri::Builder::default();
    #[cfg(target_os = "ios")]
    let builder = builder.plugin(
        tauri::plugin::Builder::<tauri::Wry>::new("ios-runtime")
            .js_init_script("Object.defineProperty(window, '__YAPPERS_IOS__', { value: true });")
            .build(),
    );
    #[cfg(target_os = "android")]
    let builder = builder
        .plugin(android_vault::init())
        .plugin(android_audio::init());
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.manage(startup_notice_commands::StartupStoreNoticeState::new(
        startup_guard
            .as_ref()
            .and_then(single_instance::StartupGuard::store_notice),
    ));
    #[cfg(any(target_os = "android", target_os = "ios"))]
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
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(
        tauri_plugin_opener::Builder::new()
            .open_js_links_on_click(false)
            .build(),
    );
    #[cfg(all(feature = "webdriver", target_os = "linux"))]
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
            #[cfg(target_os = "linux")]
            register_appimage_deep_links(app);
            // Plan slice M07i: a bundled operator mailbox route lives here.
            let resource_dir = app.path().resource_dir().ok();
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let startup_data_dir = Some(app.path().app_data_dir()?);
            let startup = startup_recovery::DesktopStartup::new(startup_data_dir, resource_dir);
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            startup.set_migration(startup_migration);
            // R-DESK-3: a failed open never fails setup; the window opens on the startup error
            // screen, whose Retry opens the state again (`startup_recovery.rs`).
            let opened = tauri::async_runtime::block_on(startup.open());
            app.manage(startup);
            #[cfg(target_os = "ios")]
            {
                install_ios_native_bridge(app);
                install_ios_deep_links(app);
            }
            window_lifecycle::install(app)?;
            if let Ok(state) = opened {
                app.manage(state);
                start_services(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            windows_startup::get_start_with_windows,
            windows_startup::set_start_with_windows,
            mobile_audio_commands::mobile_audio_state,
            mobile_audio_commands::mobile_audio_set_speaker,
            startup_notice_commands::get_startup_store_notice,
            startup_notice_commands::acknowledge_startup_store_notice,
            startup_recovery::retry_startup_open,
            startup_recovery::move_data_aside_and_restart,
            commands::get_desktop_build_provenance,
            commands::get_app_snapshot,
            state::mirror_spaces::scoped_mirror_spaces,
            state::mirror_spaces::scoped_set_mirror_space,
            commands::get_account_sync_diagnostic,
            commands::get_dm_history_sync_status,
            commands::get_network_diagnostic,
            app_health_commands::get_app_health,
            commands::get_connected_peers,
            commands::create_account,
            commands::resume_account_backup,
            commands::confirm_account_backup,
            commands::import_account,
            commands::enable_device_admin,
            commands::start_device_pairing,
            commands::resume_device_pairing,
            commands::cancel_device_pairing,
            commands::approve_pairing,
            commands::prepare_friend_invite,
            commands::request_friend,
            commands::accept_contact,
            commands::send_packet,
            commands::pick_space_attachments,
            commands::discard_space_attachment_selection,
            commands::remove_space_attachment_selection_file,
            commands::get_conversation_page,
            commands::get_conversation_page_around,
            commands::get_conversation_placeholders,
            commands::send_direct_message,
            commands::edit_direct_message,
            commands::delete_direct_message,
            commands::mark_conversation_read,
            commands::clear_conversation_history,
            commands::get_recent_activity,
            commands::get_content_resource_settings,
            commands::preview_content_resource_settings,
            commands::current_device_revocation,
            commands::update_content_resource_settings,
            commands::get_activity_page,
            commands::retry_delivery,
            commands::cancel_delivery,
            commands::revoke_device,
            commands::ignore_contact,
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
            deadhand_commands::deadhand_status,
            deadhand_commands::deadhand_set_panic,
            deadhand_commands::deadhand_set_duress,
            deadhand_commands::deadhand_set_inactivity,
            deadhand_commands::deadhand_panic,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            window_lifecycle::reveal_main_window,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            window_lifecycle::summon_main_window,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            window_lifecycle::set_main_window_background,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            window_lifecycle::set_tray_locale,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            window_lifecycle::get_tray_labels,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            system_notification::show_system_notification,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            save_file_commands::save_logs,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            save_file_commands::save_recovery_words,
            scoped_commands::scoped_list_spaces,
            scoped_commands::scoped_spaces_dashboard,
            scoped_commands::scoped_create_space,
            scoped_commands::scoped_space_channels,
            scoped_commands::scoped_create_channel,
            scoped_commands::scoped_channel_messages,
            scoped_commands::scoped_channel_messages_around,
            scoped_commands::scoped_send_message,
            scoped_commands::scoped_edit_message,
            scoped_commands::scoped_delete_message,
            scoped_commands::scoped_mark_channel_read,
            scoped_commands::scoped_space_members_page,
            scoped_commands::scoped_request_member_cards,
            scoped_commands::scoped_member_photo,
            scoped_commands::scoped_set_on_screen,
            state::scoped_session_priority::scoped_update_session_priorities,
            scoped_commands::scoped_create_invite_link,
            scoped_commands::scoped_cancel_invite,
            scoped_commands::scoped_targeted_invites,
            scoped_commands::scoped_redeem_invite_link,
            scoped_commands::scoped_set_reaction,
            scoped_commands::scoped_message_reactors,
            scoped_commands::scoped_pin_message,
            scoped_commands::scoped_unpin_message,
            scoped_commands::scoped_pinned_messages,
            scoped_commands::scoped_space_presence,
            scoped_commands::contact_presence,
            scoped_commands::scoped_set_typing,
            scoped_commands::scoped_channel_typers,
            scoped_commands::get_presence_settings,
            scoped_commands::set_presence_settings,
            scoped_settings_commands::scoped_create_category,
            scoped_settings_commands::scoped_rename_category,
            scoped_settings_commands::scoped_archive_category,
            scoped_settings_commands::scoped_move_channel,
            scoped_settings_commands::scoped_update_channel,
            scoped_settings_commands::scoped_delete_channel,
            scoped_settings_commands::scoped_rename_space,
            scoped_settings_commands::scoped_delete_space,
            scoped_settings_commands::scoped_search_messages,
            scoped_settings_commands::scoped_set_space_avatar,
            scoped_settings_commands::scoped_clear_space_avatar,
            scoped_settings_commands::scoped_space_avatar_image,
            scoped_settings_commands::scoped_fetch_space_avatar,
            scoped_settings_commands::scoped_join_policy,
            scoped_settings_commands::scoped_set_join_policy,
            scoped_settings_commands::scoped_history_policy,
            scoped_settings_commands::scoped_set_history_policy,
            scoped_settings_commands::scoped_create_join_link,
            scoped_settings_commands::scoped_redeem_join_link,
            scoped_settings_commands::scoped_pending_join_requests,
            scoped_settings_commands::scoped_approve_join_request,
            scoped_settings_commands::scoped_deny_join_request,
            scoped_attachment_commands::scoped_send_attachments,
            scoped_attachment_commands::scoped_fetch_attachment,
            scoped_attachment_commands::scoped_export_attachment,
            scoped_attachment_commands::scoped_preview_attachment,
            attachment_thumbnail_commands::attachment_selection_thumbnail,
            attachment_thumbnail_commands::attachment_stored_thumbnail,
            attachment_image_preview_commands::attachment_selection_image_preview,
            attachment_image_preview_commands::attachment_stored_image_preview,
            attachment_safety_commands::attachment_content_safety,
            attachment_safety_commands::attachment_reveal_saved,
            scoped_moderation_commands::scoped_kick_member,
            scoped_moderation_commands::scoped_ban_member,
            scoped_moderation_commands::scoped_unban_member,
            scoped_moderation_commands::scoped_leave_space,
            scoped_moderation_commands::scoped_space_moderation,
            scoped_moderation_commands::scoped_moderation_log,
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
            scoped_role_commands::scoped_cut_member_use,
            scoped_role_commands::scoped_transfer_ownership,
            scoped_channel_access_commands::scoped_channel_access,
            scoped_channel_access_commands::scoped_grant_channel_access,
            scoped_channel_access_commands::scoped_revoke_channel_access,
            scoped_voice_commands::scoped_voice_devices,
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
            scoped_voice_commands::scoped_voice_set_input_sensitivity,
            scoped_voice_commands::scoped_voice_mic_test,
            scoped_voice_commands::scoped_voice_peer_volumes,
            scoped_voice_commands::scoped_voice_set_peer_volume,
            dm_call_commands::dm_call_start,
            dm_call_commands::dm_call_accept,
            dm_call_commands::dm_call_decline,
            dm_call_commands::dm_call_hang_up,
            dm_call_commands::dm_call_set_flags,
            dm_call_commands::dm_call_state,
            dm_call_commands::dm_call_speakers,
            dm_call_commands::dm_call_log,
            screen_share_commands::screen_share_settings,
            screen_share_commands::screen_share_set_help_relay,
            screen_share_commands::screen_share_set_stream_volume,
            screen_share_commands::screen_share_state,
            screen_share_commands::screen_share_streamers,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            screen_share_commands::screen_share_arm_capture,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            screen_share_commands::screen_share_disarm_capture,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            screen_share_commands::screen_share_start,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            screen_share_commands::screen_share_push_frame,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            screen_share_commands::screen_share_update,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            screen_share_commands::screen_share_stop,
            screen_share_commands::screen_share_watch,
            screen_share_commands::screen_share_watch_video,
            screen_share_commands::screen_share_request_keyframe,
            screen_share_commands::screen_share_report_decoder,
            screen_share_commands::screen_share_ack_frames,
            screen_share_commands::screen_share_unwatch,
            #[cfg(target_os = "macos")]
            screen_share_native_commands::screen_share_start_native,
            #[cfg(target_os = "macos")]
            screen_share_native_commands::screen_share_change_source_native,
            #[cfg(target_os = "macos")]
            screen_share_native_commands::screen_share_cancel_pick_native,
            #[cfg(target_os = "macos")]
            screen_share_native_commands::screen_share_update_native,
            #[cfg(target_os = "macos")]
            screen_share_native_commands::screen_share_open_capture_settings,
            dm_attachment_commands::pick_dm_attachments,
            dm_attachment_commands::discard_dm_attachment_selection,
            dm_attachment_commands::remove_dm_attachment_selection_file,
            dm_attachment_commands::dm_send_attachments,
            dm_attachment_commands::dm_fetch_attachment,
            dm_attachment_commands::dm_cancel_attachment_fetch,
            dm_attachment_commands::dm_export_attachment,
            dm_attachment_commands::dm_preview_attachment,
            dm_attachment_commands::dm_shared_content,
            dm_attachment_commands::scoped_shared_content,
            composer_attachment_commands::stage_pasted_space_attachment,
            composer_attachment_commands::stage_pasted_dm_attachment,
            composer_attachment_commands::add_dropped_space_attachments,
            composer_attachment_commands::add_dropped_dm_attachments,
            mailbox_commands::mailbox_settings,
            mailbox_commands::set_mailbox_settings,
            mailbox_commands::test_mailbox,
            relay_commands::relay_settings,
            relay_commands::set_relay_settings,
            relay_commands::test_relay,
            short_code_commands::current_friend_short_code,
            short_code_commands::friend_short_code,
            short_code_commands::rotate_friend_short_code,
            short_code_commands::create_space_short_code,
            short_code_commands::space_short_codes,
            short_code_commands::revoke_space_short_code,
            short_code_commands::resolve_short_code,
            short_code_commands::request_friend_by_code,
            short_code_commands::request_friend_from_space,
            short_code_commands::join_space_by_code,
            link_preview_commands::scoped_preview_join,
            link_preview_commands::fetch_link_image,
            link_preview_commands::cancel_link_image,
            link_preview_commands::fetch_link_metadata,
            link_preview_commands::fetch_link_media,
            link_video_window::link_video_window_supported,
            #[cfg(target_os = "macos")]
            link_video_window::macos::link_video_open,
            #[cfg(target_os = "macos")]
            link_video_window::macos::link_video_close
        ]);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder
        // The files the operating system drops on the window are the only paths a drop may add to
        // a message's files (`state/composer_attachments.rs`): the page cannot name others.
        .on_window_event(|window, event| {
            let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event
            else {
                return;
            };
            if let Some(state) = window.try_state::<state::DesktopState>() {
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
        }
    });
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

/// A deb or rpm install registers the `iroh-hub` scheme through its desktop
/// entry; an AppImage has none, so it registers its current path at startup.
/// A failed registration costs only deep links, never startup.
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

/// Everything that runs once the desktop state is managed: at setup after a good open, or when the
/// startup error screen's Retry opened it (`startup_recovery.rs`).
fn start_services(app: &AppHandle) {
    invalidation::spawn(app.clone());
    scoped_voice_commands::spawn_events(app.clone());
    dm_call_commands::spawn_events(app.clone());
    relay_commands::spawn_events(app.clone());
    typing_events::spawn_events(app.clone());
    screen_share_commands::spawn_events(app.clone());
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    screen_share_commands::install_capture_guard(app);
    deadhand_commands::install(app);
    spawn_restore_progress(app.clone());
    spawn_network_start(app.clone());
    spawn_content_storage_start(app.clone());
    spawn_content_gc(app.clone());
    content_signals::spawn(app.clone());
}

fn spawn_network_start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Some(revision) = app.state::<state::DesktopState>().start_network().await {
            commands::emit_revision(&app, revision);
        }
        if let Ok(Some(snapshot)) = app
            .state::<state::DesktopState>()
            .prepare_friend_invite_if_network_running()
            .await
        {
            commands::emit_revision(&app, snapshot.revision());
        }
    });
}

fn spawn_restore_progress(app: AppHandle) {
    let mut progress = app
        .state::<state::DesktopState>()
        .subscribe_restore_progress();
    tauri::async_runtime::spawn(async move {
        while progress.changed().await.is_ok() {
            let revision = *progress.borrow_and_update();
            if let Some(revision) = revision {
                commands::emit_revision(&app, revision);
            }
        }
    });
}

fn spawn_content_storage_start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Some(revision) = app
            .state::<state::DesktopState>()
            .start_content_storage()
            .await
        {
            commands::emit_revision(&app, revision);
        }
    });
}

fn spawn_content_gc(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(15 * 60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        content_gc_loop(interval, || async {
            let state = app.state::<state::DesktopState>();
            let before = state.revision();
            let result = state.run_content_gc_maintenance().await;
            let after = state.revision();
            if result.is_err() || after != before {
                commands::emit_revision(&app, after);
            }
            result
        })
        .await;
    });
}

async fn content_gc_loop<F, Fut>(mut interval: tokio::time::Interval, mut maintain: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<(), hub_app::ContentPinReconciliationError>>,
{
    interval.tick().await;
    loop {
        interval.tick().await;
        let _ = maintain().await;
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn content_gc_continues_after_failed_maintenance() {
        let (send, mut receive) = tokio::sync::mpsc::channel(2);
        let mut count = 0;
        let task = tokio::spawn(super::content_gc_loop(
            tokio::time::interval(std::time::Duration::from_millis(1)),
            move || {
                let send = send.clone();
                count += 1;
                let attempt = count;
                async move {
                    let _ = send.send(attempt).await;
                    if attempt == 1 {
                        Err(hub_app::ContentPinReconciliationError::ClockUnavailable)
                    } else {
                        Ok(())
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

    #[test]
    fn run_registers_every_space_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        assert_eq!(
            handler
                .matches("commands::get_desktop_build_provenance")
                .count(),
            1,
            "desktop build provenance command must be registered exactly once"
        );
        for command in [
            "commands::pick_space_attachments",
            "commands::discard_space_attachment_selection",
            "commands::remove_space_attachment_selection_file",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
    }

    /// ADR 0055 plan slice S7b1a: the scoped protocol's own commands,
    /// registered beside `run_registers_every_space_command`'s attachment
    /// picker ones, and plan slice S42d's reactions and pins.
    #[test]
    fn run_registers_every_scoped_room_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "scoped_commands::scoped_list_spaces",
            "scoped_commands::scoped_create_space",
            "scoped_commands::scoped_space_channels",
            "scoped_commands::scoped_create_channel",
            "scoped_commands::scoped_channel_messages",
            "scoped_commands::scoped_send_message",
            "scoped_commands::scoped_edit_message",
            "scoped_commands::scoped_delete_message",
            "scoped_commands::scoped_mark_channel_read",
            "scoped_commands::scoped_space_members_page",
            "scoped_commands::scoped_request_member_cards",
            "scoped_commands::scoped_member_photo",
            "scoped_commands::scoped_set_on_screen",
            "scoped_commands::scoped_create_invite_link",
            "scoped_commands::scoped_cancel_invite",
            "scoped_commands::scoped_targeted_invites",
            "scoped_commands::scoped_redeem_invite_link",
            "scoped_commands::scoped_set_reaction",
            "scoped_commands::scoped_message_reactors",
            "scoped_commands::scoped_pin_message",
            "scoped_commands::scoped_unpin_message",
            "scoped_commands::scoped_pinned_messages",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
    }

    /// ADR 0055 plan slice S7b1b: categories and channel order, search, the
    /// Space avatar and approval joins, registered beside S7b1a's commands,
    /// and plan slice S41d's channel and Space settings.
    #[test]
    fn run_registers_every_scoped_settings_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "scoped_settings_commands::scoped_create_category",
            "scoped_settings_commands::scoped_rename_category",
            "scoped_settings_commands::scoped_archive_category",
            "scoped_settings_commands::scoped_move_channel",
            "scoped_settings_commands::scoped_update_channel",
            "scoped_settings_commands::scoped_delete_channel",
            "scoped_settings_commands::scoped_rename_space",
            "scoped_settings_commands::scoped_delete_space",
            "scoped_settings_commands::scoped_search_messages",
            "scoped_settings_commands::scoped_set_space_avatar",
            "scoped_settings_commands::scoped_clear_space_avatar",
            "scoped_settings_commands::scoped_space_avatar_image",
            "scoped_settings_commands::scoped_fetch_space_avatar",
            "scoped_settings_commands::scoped_join_policy",
            "scoped_settings_commands::scoped_set_join_policy",
            "scoped_settings_commands::scoped_history_policy",
            "scoped_settings_commands::scoped_set_history_policy",
            "scoped_settings_commands::scoped_create_join_link",
            "scoped_settings_commands::scoped_redeem_join_link",
            "scoped_settings_commands::scoped_pending_join_requests",
            "scoped_settings_commands::scoped_approve_join_request",
            "scoped_settings_commands::scoped_deny_join_request",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
    }

    /// ADR 0055 plan slice S7b1c: sending, fetching and exporting scoped
    /// attachments, and (plan slice T4) previewing one, registered beside the
    /// other scoped commands.
    #[test]
    fn run_registers_every_scoped_attachment_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "scoped_attachment_commands::scoped_send_attachments",
            "scoped_attachment_commands::scoped_fetch_attachment",
            "scoped_attachment_commands::scoped_export_attachment",
            "scoped_attachment_commands::scoped_preview_attachment",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
    }

    /// ADR 0055 plan slice S36a: kick, ban, unban and leave, and the local
    /// account's standing to use them, registered beside the other scoped
    /// commands.
    #[test]
    fn run_registers_every_scoped_moderation_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "scoped_moderation_commands::scoped_kick_member",
            "scoped_moderation_commands::scoped_ban_member",
            "scoped_moderation_commands::scoped_unban_member",
            "scoped_moderation_commands::scoped_leave_space",
            "scoped_moderation_commands::scoped_space_moderation",
            "scoped_moderation_commands::scoped_moderation_log",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
    }

    /// Test round 1, wave 4: pasted and dropped files, for a Space channel and for a DM,
    /// registered beside the picker's commands.
    #[test]
    fn run_registers_every_composer_attachment_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "composer_attachment_commands::stage_pasted_space_attachment",
            "composer_attachment_commands::stage_pasted_dm_attachment",
            "composer_attachment_commands::add_dropped_space_attachments",
            "composer_attachment_commands::add_dropped_dm_attachments",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
    }

    /// Test round 1, wave 4: the window hands the files a drop names to the state, which is the
    /// only way a drop command accepts a path.
    #[test]
    fn run_grants_the_paths_a_window_drop_names() {
        let source = include_str!("lib.rs");
        let hook = source
            .split_once(".on_window_event(|window, event| {")
            .and_then(|(_, rest)| rest.split_once(".build(context)"))
            .map(|(hook, _)| hook)
            .expect("the window event hook is present");
        assert!(hook.contains("DragDropEvent::Drop"));
        assert!(hook.contains("state.grant_dropped_paths(paths)"));
    }

    /// Test round 1, T34: the word filter, its review queue and the
    /// composer's check, registered beside the other scoped commands.
    #[test]
    fn run_registers_every_scoped_word_filter_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "scoped_word_filter_commands::scoped_word_filter",
            "scoped_word_filter_commands::scoped_set_word_filter",
            "scoped_word_filter_commands::scoped_held_messages",
            "scoped_word_filter_commands::scoped_approve_message",
            "scoped_word_filter_commands::scoped_check_outgoing_text",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
    }

    /// ADR 0055 plan slice S36b: Space roles and the Admin class, and plan
    /// slice S38's ownership transfer, registered beside the other scoped
    /// commands.
    #[test]
    fn run_registers_every_scoped_role_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "scoped_role_commands::scoped_space_roles",
            "scoped_role_commands::scoped_define_role",
            "scoped_role_commands::scoped_update_role",
            "scoped_role_commands::scoped_delete_role",
            "scoped_role_commands::scoped_assign_role",
            "scoped_role_commands::scoped_unassign_role",
            "scoped_role_commands::scoped_appoint_admin",
            "scoped_role_commands::scoped_remove_admin",
            "scoped_role_commands::scoped_cut_member_use",
            "scoped_role_commands::scoped_transfer_ownership",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
    }

    /// ADR 0055 plan slice S36c: a channel's access list, registered beside
    /// the other scoped commands.
    #[test]
    fn run_registers_every_scoped_channel_access_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "scoped_channel_access_commands::scoped_channel_access",
            "scoped_channel_access_commands::scoped_grant_channel_access",
            "scoped_channel_access_commands::scoped_revoke_channel_access",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
    }

    /// Test round 1, T29h and T23: the DM file and shared content commands,
    /// registered beside the DM call ones.
    #[test]
    fn run_registers_every_dm_attachment_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "dm_attachment_commands::pick_dm_attachments",
            "dm_attachment_commands::discard_dm_attachment_selection",
            "dm_attachment_commands::remove_dm_attachment_selection_file",
            "dm_attachment_commands::dm_send_attachments",
            "dm_attachment_commands::dm_fetch_attachment",
            "dm_attachment_commands::dm_cancel_attachment_fetch",
            "dm_attachment_commands::dm_export_attachment",
            "dm_attachment_commands::dm_preview_attachment",
            "dm_attachment_commands::dm_shared_content",
            "dm_attachment_commands::scoped_shared_content",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
    }

    /// Test round 1, T30: the app password and lock commands, registered
    /// beside the account ones.
    #[test]
    fn run_registers_every_app_lock_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "app_lock_commands::app_password_status",
            "app_lock_commands::app_password_set",
            "app_lock_commands::app_password_remove",
            "app_lock_commands::app_unlock",
            "app_lock_commands::app_lock",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
    }

    /// The hidden-until-painted reveal and the look's window colour go
    /// through Hub's own window commands, on desktop only.
    #[test]
    fn run_registers_the_window_commands_on_desktop() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        let desktop_only = r#"#[cfg(not(any(target_os = "android", target_os = "ios")))]"#;
        for command in [
            "window_lifecycle::reveal_main_window",
            "window_lifecycle::summon_main_window",
            "window_lifecycle::set_main_window_background",
        ] {
            let registration = format!("{desktop_only}\n            {command},");
            assert!(
                handler.contains(&registration),
                "missing desktop-only Tauri command registration: {command}"
            );
        }
    }

    /// System notifications go through Hub's own command, so a click on one
    /// can be heard where the platform allows: on desktop only.
    #[test]
    fn run_registers_the_system_notification_command_on_desktop() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        let desktop_only = r#"#[cfg(not(any(target_os = "android", target_os = "ios")))]"#;
        let registration =
            format!("{desktop_only}\n            system_notification::show_system_notification,");
        assert!(
            handler.contains(&registration),
            "missing desktop-only Tauri command registration"
        );
    }
}
