mod app_lock_commands;
mod attachment_image_preview_commands;
mod attachment_safety_commands;
mod attachment_thumbnail_commands;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub mod audio;
mod commands;
mod composer_attachment_commands;
mod content_signals;
mod deadhand_commands;
mod dm_attachment_commands;
mod dm_call_commands;
mod invalidation;
mod latency_trace;
mod link_image;
mod link_metadata;
mod link_preview_commands;
mod log_capture;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod log_redaction;
mod mailbox_commands;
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
mod short_code_commands;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod single_instance;
mod startup_notice_commands;
mod state;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod system_notification;
mod typing_events;
mod voice_audio;
#[cfg(any(target_os = "android", target_os = "ios"))]
#[path = "mobile_lifecycle.rs"]
mod window_lifecycle;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod window_lifecycle;

use tauri::{AppHandle, Manager};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // The log ring "Save logs" reads (test round 1, T26); with
    // `HUB_TRACE_LATENCY` set the lines also go to stderr (MC3).
    log_capture::install();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let mut context = tauri::generate_context!();
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let context = tauri::generate_context!();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let startup_guard = single_instance::prepare_context(&mut context)
        .expect("desktop instance scope must initialize before startup");
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let startup_data_dir = Some(startup_guard.data_dir().to_path_buf());
    let builder = tauri::Builder::default();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.manage(startup_notice_commands::StartupStoreNoticeState::new(
        startup_guard.store_notice(),
    ));
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let builder = builder.manage(startup_notice_commands::StartupStoreNoticeState::new(None));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
        window_lifecycle::show_main_window(app);
    }));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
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
            // Plan slice M07i: a bundled operator mailbox route lives here.
            let resource_dir = app.path().resource_dir().ok();
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            let data_dir = startup_data_dir.as_deref();
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let mobile_data_dir = app.path().app_data_dir()?;
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let data_dir = Some(mobile_data_dir.as_path());
            let opened = state::DesktopState::open_embedded(data_dir, resource_dir.as_deref());
            let state = match tauri::async_runtime::block_on(opened) {
                Ok(state) => state,
                Err(error) => {
                    if let Some(failure) = state::DesktopStartupFailure::from_open_error(&error) {
                        app.manage(failure);
                        window_lifecycle::install(app)?;
                        return Ok(());
                    }
                    return Err(error.into());
                }
            };
            app.manage(state);
            window_lifecycle::install(app)?;
            invalidation::spawn(app.handle().clone());
            scoped_voice_commands::spawn_events(app.handle().clone());
            dm_call_commands::spawn_events(app.handle().clone());
            relay_commands::spawn_events(app.handle().clone());
            typing_events::spawn_events(app.handle().clone());
            screen_share_commands::spawn_events(app.handle().clone());
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            screen_share_commands::install_capture_guard(app);
            deadhand_commands::install(app.handle());
            spawn_network_start(app.handle().clone());
            spawn_content_storage_start(app.handle().clone());
            spawn_content_gc(app.handle().clone());
            content_signals::spawn(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            startup_notice_commands::get_startup_store_notice,
            startup_notice_commands::acknowledge_startup_store_notice,
            commands::get_desktop_build_provenance,
            commands::get_app_snapshot,
            commands::get_account_sync_diagnostic,
            commands::get_network_diagnostic,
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
            commands::send_direct_message,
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
            scoped_commands::scoped_space_members,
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
            link_preview_commands::fetch_link_metadata,
            link_preview_commands::fetch_link_media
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
    app.manage(startup_guard);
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
    fn content_storage_start_is_spawned_after_window_lifecycle_install() {
        let source = include_str!("lib.rs");
        let setup = source
            .split_once(".setup(|app| {")
            .and_then(|(_, rest)| rest.split_once(".invoke_handler("))
            .map(|(setup, _)| setup)
            .expect("Tauri setup closure is present");
        let blocking_init = ["block_on(state.", "initialize_content_storage())"].concat();
        assert!(
            !setup.contains(&blocking_init),
            "setup must not synchronously block on content storage initialization"
        );
        let install_at = setup
            .find("window_lifecycle::install(app)?;")
            .expect("window_lifecycle::install is called during setup");
        let spawn_at = setup
            .find("spawn_content_storage_start(app.handle().clone());")
            .expect("content storage start task is spawned during setup");
        assert!(
            install_at < spawn_at,
            "content storage start must be spawned after window_lifecycle::install"
        );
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
            "scoped_commands::scoped_space_members",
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

    /// Plan slice V8: the voice channel commands, registered beside the
    /// other scoped commands, and the task sending their events started
    /// with the state invalidations'.
    #[test]
    fn run_registers_every_scoped_voice_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "scoped_voice_commands::scoped_voice_devices",
            "scoped_voice_commands::scoped_voice_select_devices",
            "scoped_voice_commands::scoped_voice_join",
            "scoped_voice_commands::scoped_voice_leave",
            "scoped_voice_commands::scoped_voice_set_flags",
            "scoped_voice_commands::scoped_voice_set_push_to_talk",
            "scoped_voice_commands::scoped_voice_set_transmit",
            "scoped_voice_commands::scoped_voice_state",
            "scoped_voice_commands::scoped_voice_participants",
            "scoped_voice_commands::scoped_voice_speakers",
            "scoped_voice_commands::scoped_voice_set_noise_suppression",
            "scoped_voice_commands::scoped_voice_set_input_sensitivity",
            "scoped_voice_commands::scoped_voice_mic_test",
            "scoped_voice_commands::scoped_voice_peer_volumes",
            "scoped_voice_commands::scoped_voice_set_peer_volume",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
        let setup = source
            .split_once(".setup(|app| {")
            .and_then(|(_, rest)| rest.split_once(".invoke_handler("))
            .map(|(setup, _)| setup)
            .expect("Tauri setup closure is present");
        let invalidations = setup
            .find("invalidation::spawn(app.handle().clone());")
            .expect("the state invalidation task is spawned during setup");
        let voice_events = setup
            .find("scoped_voice_commands::spawn_events(app.handle().clone());")
            .expect("the voice events task is spawned during setup");
        assert!(
            invalidations < voice_events,
            "the voice events task starts beside the state invalidations'"
        );
    }

    /// DM voice calls (`docs/design/dm-calls.md`): the call commands,
    /// registered beside the voice channel ones, and the task sending their
    /// events started with the state invalidations'.
    #[test]
    fn run_registers_every_dm_call_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "dm_call_commands::dm_call_start",
            "dm_call_commands::dm_call_accept",
            "dm_call_commands::dm_call_decline",
            "dm_call_commands::dm_call_hang_up",
            "dm_call_commands::dm_call_set_flags",
            "dm_call_commands::dm_call_state",
            "dm_call_commands::dm_call_log",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
        let setup = source
            .split_once(".setup(|app| {")
            .and_then(|(_, rest)| rest.split_once(".invoke_handler("))
            .map(|(setup, _)| setup)
            .expect("Tauri setup closure is present");
        let invalidations = setup
            .find("invalidation::spawn(app.handle().clone());")
            .expect("the state invalidation task is spawned during setup");
        let dm_call_events = setup
            .find("dm_call_commands::spawn_events(app.handle().clone());")
            .expect("the DM call events task is spawned during setup");
        assert!(
            invalidations < dm_call_events,
            "the DM call events task starts beside the state invalidations'"
        );
    }

    /// Test round 1, T13 (SS3): the screen share commands, registered beside
    /// the DM call ones, the task sending their event started with the state
    /// invalidations', and the webview's capture guard hooked in once the
    /// desktop state is managed.
    #[test]
    fn run_registers_every_screen_share_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "screen_share_commands::screen_share_settings",
            "screen_share_commands::screen_share_set_help_relay",
            "screen_share_commands::screen_share_set_stream_volume",
            "screen_share_commands::screen_share_state",
            "screen_share_commands::screen_share_streamers",
            "screen_share_commands::screen_share_arm_capture",
            "screen_share_commands::screen_share_disarm_capture",
            "screen_share_commands::screen_share_start",
            "screen_share_commands::screen_share_push_frame",
            "screen_share_commands::screen_share_update",
            "screen_share_commands::screen_share_stop",
            "screen_share_commands::screen_share_watch",
            "screen_share_commands::screen_share_watch_video",
            "screen_share_commands::screen_share_request_keyframe",
            "screen_share_commands::screen_share_report_decoder",
            "screen_share_commands::screen_share_ack_frames",
            "screen_share_commands::screen_share_unwatch",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
        let setup = source
            .split_once(".setup(|app| {")
            .and_then(|(_, rest)| rest.split_once(".invoke_handler("))
            .map(|(setup, _)| setup)
            .expect("Tauri setup closure is present");
        let invalidations = setup
            .find("invalidation::spawn(app.handle().clone());")
            .expect("the state invalidation task is spawned during setup");
        let events = setup
            .find("screen_share_commands::spawn_events(app.handle().clone());")
            .expect("the screen share event task is spawned during setup");
        assert!(
            invalidations < events,
            "the screen share event task starts beside the state invalidations'"
        );
        let managed_at = setup
            .find("app.manage(state);")
            .expect("the desktop state is managed during setup");
        let guard_at = setup
            .find("screen_share_commands::install_capture_guard(app);")
            .expect("the capture guard is installed during setup");
        assert!(
            managed_at < guard_at,
            "the capture guard asks the managed desktop state's gate"
        );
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

    /// Test round 1, T44: the deadhand commands, registered beside the app
    /// lock ones, and its timer installed once the desktop state is managed.
    #[test]
    fn run_registers_every_deadhand_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "deadhand_commands::deadhand_status",
            "deadhand_commands::deadhand_set_panic",
            "deadhand_commands::deadhand_set_duress",
            "deadhand_commands::deadhand_set_inactivity",
            "deadhand_commands::deadhand_panic",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
        let setup = source
            .split_once(".setup(|app| {")
            .and_then(|(_, rest)| rest.split_once(".invoke_handler("))
            .map(|(setup, _)| setup)
            .expect("Tauri setup closure is present");
        let managed_at = setup
            .find("app.manage(state);")
            .expect("the desktop state is managed during setup");
        let installed_at = setup
            .find("deadhand_commands::install(app.handle());")
            .expect("the deadhand timer is installed during setup");
        assert!(managed_at < installed_at);
    }

    /// Plan slice M07i: the mailbox settings commands, registered beside the
    /// others, and the app's resource directory handed to the desktop state,
    /// where a bundled operator mailbox route is found.
    #[test]
    fn run_registers_every_mailbox_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "mailbox_commands::mailbox_settings",
            "mailbox_commands::set_mailbox_settings",
            "mailbox_commands::test_mailbox",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
        let setup = source
            .split_once(".setup(|app| {")
            .and_then(|(_, rest)| rest.split_once(".invoke_handler("))
            .map(|(setup, _)| setup)
            .expect("Tauri setup closure is present");
        assert!(setup.contains("app.path().resource_dir()"));
        assert!(setup.contains("resource_dir.as_deref()"));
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

    /// Plan slice N1: the relay settings commands, registered beside the
    /// others, and the task sending the relay status event started with the
    /// state invalidations'.
    #[test]
    fn run_registers_every_relay_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "relay_commands::relay_settings",
            "relay_commands::set_relay_settings",
            "relay_commands::test_relay",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
        let setup = source
            .split_once(".setup(|app| {")
            .and_then(|(_, rest)| rest.split_once(".invoke_handler("))
            .map(|(setup, _)| setup)
            .expect("Tauri setup closure is present");
        let invalidations = setup
            .find("invalidation::spawn(app.handle().clone());")
            .expect("the state invalidation task is spawned during setup");
        let relay_events = setup
            .find("relay_commands::spawn_events(app.handle().clone());")
            .expect("the relay status task is spawned during setup");
        assert!(
            invalidations < relay_events,
            "the relay status task starts beside the state invalidations'"
        );
    }

    /// Plan slices S44f and S45c: the presence and typing commands,
    /// registered beside the others, and the task sending the typing event
    /// started with the state invalidations'.
    #[test]
    fn run_registers_every_presence_command() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "scoped_commands::scoped_space_presence",
            "scoped_commands::scoped_set_typing",
            "scoped_commands::scoped_channel_typers",
            "scoped_commands::get_presence_settings",
            "scoped_commands::set_presence_settings",
        ] {
            assert!(
                handler.contains(command),
                "missing Tauri command registration: {command}"
            );
        }
        let setup = source
            .split_once(".setup(|app| {")
            .and_then(|(_, rest)| rest.split_once(".invoke_handler("))
            .map(|(setup, _)| setup)
            .expect("Tauri setup closure is present");
        let invalidations = setup
            .find("invalidation::spawn(app.handle().clone());")
            .expect("the state invalidation task is spawned during setup");
        let typing_events = setup
            .find("typing_events::spawn_events(app.handle().clone());")
            .expect("the typing event task is spawned during setup");
        assert!(
            invalidations < typing_events,
            "the typing event task starts beside the state invalidations'"
        );
    }
}
