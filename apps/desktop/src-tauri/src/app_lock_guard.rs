//! One guard at the command boundary for the app lock (L15): while the UI is
//! locked, a command runs only when it is in [`ALLOWED_WHILE_LOCKED`]. Every
//! other one is refused with `app_locked` before it runs, whatever the renderer
//! asks, so a new command stays refused until someone classifies it.
//!
//! Allowed while locked: the lock, unlock and app-lifecycle commands the lock
//! screen and startup need; the reads the notification engine and the hidden UI
//! make (a locked app keeps its network and content-free notifications
//! running, `state/app_lock.rs`); call, voice and share controls a person may
//! use from the lock screen (decline, mute, hang up, leave, stop; never a
//! screen share's frames, as a lock never keeps showing the screen); OS and push
//! callbacks; and cancellations and send-queue bookkeeping that only end work
//! already started. Everything that sends, changes, exports or opens data is in
//! [`REFUSED_WHILE_LOCKED`]. The test below keeps the two lists an exact,
//! disjoint split of the commands `lib.rs` registers.

use tauri::{Manager, Runtime, ipc::Invoke};

use crate::command_error::CommandError;
use crate::state::{AppLockErrorKind, DesktopStateError};

pub(crate) const ALLOWED_WHILE_LOCKED: &[&str] = &[
    "account_backup_status",
    "accounts_add",
    "accounts_avatar",
    "accounts_bind_ui",
    "accounts_list",
    "accounts_report_unread",
    "accounts_set_auto_open",
    "accounts_switch",
    "acknowledge_startup_store_notice",
    "app_lock",
    "app_password_status",
    "app_unlock",
    "app_unlock_biometric",
    "attachment_download_progress",
    "chat_lock_close",
    "chat_lock_status",
    "clear_system_notifications",
    "yapp_reminders_ack",
    "webxdc_set_theme",
    "connection_privacy_get",
    "contact_presence",
    "content_cache_usage",
    "count_device_messages",
    "current_device_revocation",
    "current_friend_short_code",
    "deadhand_panic",
    "deadhand_status",
    "dm_call_decline",
    "dm_call_hang_up",
    "dm_call_log",
    "dm_call_set_flags",
    "dm_call_speakers",
    "dm_call_state",
    "dm_cancel_attachment_fetch",
    "dm_history_share_pending",
    "dm_history_share_state",
    "friend_request_sources",
    "get_account_sync_diagnostic",
    "get_activity_page",
    "get_app_health",
    "get_app_snapshot",
    "get_connected_peers",
    "get_content_resource_settings",
    "storage_snapshot",
    "get_conversation_page",
    "get_conversation_page_around",
    "get_conversation_placeholders",
    "get_desktop_build_provenance",
    "get_dm_history_sync_status",
    "get_dm_summary_pages",
    "get_message_deliveries",
    "get_network_diagnostic",
    "get_presence_settings",
    "get_receipt_settings",
    "get_recent_activity",
    "get_start_with_windows",
    "get_startup_phase",
    "get_startup_store_notice",
    "gif_provider_key_presence",
    "link_previews_get",
    "lock_indicators",
    "lock_settings_status",
    "log_notification_gate",
    "mailbox_settings",
    "message_clock_notice",
    "mobile_audio_set_speaker",
    "mobile_audio_state",
    "pending_sends_discard",
    "pending_sends_list",
    "pending_sends_mark",
    "profile_avatar",
    "push_settings_get",
    "push_token_updated",
    "push_wake",
    "recovery_words_available",
    "recovery_words_capture",
    "relay_settings",
    "restore_backup_available",
    "retry_startup_open",
    "reveal_main_window",
    "scoped_cancel_attachment_fetch",
    "scoped_cancel_attachment_wait",
    "scoped_category_permissions",
    "scoped_channel_access",
    "scoped_channel_messages",
    "scoped_channel_messages_around",
    "scoped_channel_permissions",
    "scoped_channel_read_marker",
    "scoped_channel_typers",
    "scoped_decline_group_call",
    "scoped_group_approvals",
    "scoped_group_call_attention",
    "scoped_group_info",
    "scoped_group_members",
    "scoped_groups_page",
    "scoped_held_messages",
    "scoped_history_policy",
    "scoped_join_guard",
    "scoped_space_onboarding",
    "scoped_join_links",
    "scoped_join_policy",
    "scoped_join_request_counts",
    "scoped_list_groups",
    "scoped_list_spaces",
    "scoped_member_photo",
    "scoped_message_reactors",
    "scoped_mirror_spaces",
    "scoped_moderation_log",
    "scoped_pending_join_requests",
    "scoped_pending_joins",
    "scoped_pinned_messages",
    "scoped_poll_voters",
    "direct_poll_voters",
    "scoped_send_pacing",
    "scoped_shared_spaces",
    "scoped_space_avatar_image",
    "scoped_space_banner_image",
    "scoped_channel_cover_image",
    "scoped_space_bans",
    "scoped_space_channels",
    "scoped_space_members_by_id",
    "scoped_space_members_page",
    "scoped_space_moderation",
    "scoped_space_presence",
    "scoped_space_wake_wakers",
    "scoped_space_relay_status",
    "scoped_space_relays",
    "scoped_space_roles",
    "scoped_spaces_dashboard",
    "scoped_targeted_invites",
    "scoped_voice_devices",
    "scoped_voice_leave",
    "scoped_voice_participants",
    "scoped_voice_peer_volumes",
    "scoped_voice_set_flags",
    "scoped_voice_set_transmit",
    "scoped_voice_speakers",
    "scoped_voice_state",
    "scoped_word_filter",
    "scoped_automod",
    "screen_share_disarm_capture",
    "screen_share_subscription_status",
    "screen_share_report_media_error",
    "screen_share_report_stats",
    "screen_share_settings",
    "screen_share_state",
    "screen_share_stop",
    "screen_share_unsubscribe_all",
    "screen_share_streamers",
    "screen_share_unsubscribe",
    // Ending a grant or the overlay only takes something away.
    "screen_share_overlay_hide",
    "screen_share_revoke_draw",
    "screen_share_revoke_control",
    "screen_share_stop_control",
    "screen_share_release_control",
    // The lock screen draws the active look too; the icon carries no content.
    "set_app_icon",
    "set_background_notify_policy",
    "set_main_window_background",
    "set_tray_locale",
    "show_system_notification",
    "summon_main_window",
    "sync_status",
    "update_configuration",
    "voice_devices_changed",
    "web_storage_purge_ack",
    "web_storage_purge_pending",
    "webxdc_close",
    "webxdc_platform_status",
    "webxdc_set_bounds",
    "webxdc_set_visible",
    "webxdc_status",
    "soundboard_stop_preview",
];

/// Kept for the exhaustive split; the guard itself only reads the allow list.
#[cfg(test)]
pub(crate) const REFUSED_WHILE_LOCKED: &[&str] = &[
    // The system's microphone or camera prompt waits for an unlocked app.
    "media_access_request",
    "answer_yapp_storage_quota",
    "scoped_group_settings",
    "gif_provider_key_clear",
    "gif_provider_key_set",
    "gif_provider_key_test",
    "gif_provider_page",
    "scoped_set_automod",
    // Each read may make a code and always publishes a fresh friend invite under it.
    "friend_short_code",
    "permanent_friend_code",
    "bot_owner_confirm",
    "bot_owner_issue_code",
    "bot_owner_enter_code",
    "bot_owner_bots",
    "bot_owner_control",
    "bot_owner_unpair",
    "bot_add_preview",
    "bot_add_request",
    "local_bot_create",
    "local_bot_list",
    "local_bot_control",
    "local_bot_script_pick",
    "local_bot_install",
    "local_bot_owner_approve",
    "local_bot_pair_code",
    "local_bot_delete",
    "abandon_account_restore",
    "accept_contact",
    "accounts_remove",
    "accounts_rename",
    "accounts_set_while_inactive",
    "add_dropped_dm_attachments",
    "add_dropped_space_attachments",
    "app_password_remove",
    "app_password_set",
    "answer_pairing_words",
    "cancel_pairing_approval",
    "apply_server_link",
    "approve_pairing",
    "show_pairing_code",
    "ask_friend_for_restore_backup",
    "attachment_content_safety",
    "attachment_reveal_saved",
    "attachment_selection_image_preview",
    "attachment_selection_thumbnail",
    "attachment_selection_video_source",
    "attachment_selection_unstrippable",
    "attachment_stored_image_preview",
    "attachment_stored_thumbnail",
    "back_up_to_buddies",
    "biometric_unlock_disable",
    "biometric_unlock_enable",
    "block_contact",
    "cancel_delivery",
    "cancel_device_pairing",
    "cancel_pairing_code",
    "cancel_update",
    "chat_lock_open",
    "chat_lock_open_with_code",
    "chat_lock_reset_code",
    "chat_lock_touch",
    "chat_lock_set",
    "chat_lock_set_code",
    "chat_lock_set_entry_hidden",
    "check_mailbox_change",
    "clear_content_cache",
    "clear_conversation_history",
    "clipboard_read_text",
    "community_catalog",
    "community_check_mailbox",
    "community_check_relay",
    "confirm_account_backup",
    "confirm_mailbox_change",
    "confirm_restore_backup",
    "connection_privacy_set",
    "create_account",
    "create_space_short_code",
    "deadhand_set_duress",
    "deadhand_set_inactivity",
    "deadhand_set_panic",
    "decide_restore_answered_friends",
    "decline_friend_backup",
    "delete_device_messages",
    "delete_direct_message",
    "delete_old_data",
    "diagnostics_archive",
    "discard_dm_attachment_selection",
    "discard_space_attachment_selection",
    "dm_call_accept",
    "dm_call_accept_permission",
    "dm_call_start",
    "dm_history_share_ask",
    "dm_history_share_approve",
    "dm_history_share_cancel",
    "dm_history_share_decline",
    "dm_history_share_stop",
    "dm_export_attachment",
    "dm_fetch_attachment",
    "dm_preview_attachment",
    "dm_send_attachments",
    "dm_send_gif",
    "dm_send_sticker",
    "dm_sticker_bytes",
    "dm_shared_content",
    "download_update",
    "edit_direct_message",
    "enable_device_admin",
    "export_account_backup",
    "export_data_folder",
    "export_logs",
    "expressions_delete",
    "expressions_sticker_bytes",
    "expressions_store_sticker",
    "finish_account_backup_import",
    "ignore_contact",
    "import_account",
    "import_account_backup",
    "install_update",
    "join_space_by_code",
    "keep_unused_device",
    "link_previews_set",
    "link_video_public_host",
    "link_video_wrapper_available",
    "list_old_data",
    "mark_conversation_read",
    "merge_friend_backup",
    "move_data_aside_and_restart",
    "pending_sends_put",
    "persist_backup_preferences",
    "pin_direct_message",
    "pinned_direct_messages",
    "pick_dm_attachments",
    "pick_space_attachments",
    "prepare_friend_invite",
    "preview_content_resource_settings",
    "private_report_facts",
    "private_reports",
    "push_settings_set",
    "react_to_direct_message",
    "read_server_link",
    "recover_data_and_restart",
    "recovery_clipboard_copy",
    "remove_devices",
    "remove_dm_attachment_selection_file",
    "remove_download",
    "remove_friend",
    "remove_ignored_request",
    "remove_space_attachment_selection_file",
    "report_delivery_status",
    "request_friend",
    "request_friend_by_code",
    "request_friend_from_space",
    "request_storage_compaction",
    "reset_revoked_device",
    "resolve_private_report",
    "resolve_restore_account_backup_selection",
    "resolve_short_code",
    "restore_answered_friends",
    "restore_backup_search",
    "restore_device_review",
    "resume_account_backup",
    "resume_account_backup_import",
    "resume_device_pairing",
    "retry_delivery",
    "reveal_recovery_words",
    "revoke_device",
    "revoke_space_short_code",
    "rotate_friend_short_code",
    "rotate_permanent_friend_code",
    "rotate_space_short_code",
    "runtime_e2e_drop_files",
    "runtime_e2e_set_backup_path",
    "runtime_e2e_store_fingerprint",
    "salvage_import",
    "salvage_scan",
    "salvage_skip",
    "salvage_status",
    "save_logs",
    "save_recovery_words",
    "save_space_template",
    "save_sticker_pack",
    "scoped_accept_ownership",
    "scoped_appoint_admin",
    "scoped_approve_group_request",
    "scoped_approve_join_request",
    "scoped_approve_message",
    "scoped_archive_category",
    "scoped_assign_role",
    "scoped_add_space_sound",
    "scoped_ban_member",
    "scoped_mass_deny",
    "scoped_recent_joins",
    "scoped_set_join_guard",
    "scoped_set_space_onboarding",
    "scoped_accept_space_onboarding",
    "scoped_time_out_member",
    "scoped_cancel_invite",
    "scoped_cancel_pending_join",
    "scoped_check_outgoing_text",
    "scoped_choose_join_history",
    "scoped_clear_space_avatar",
    "scoped_clear_space_banner",
    "scoped_clear_channel_cover",
    "scoped_close_ownership_offer",
    "scoped_create_category",
    "scoped_create_channel",
    "scoped_create_group",
    "scoped_create_group_link",
    "scoped_create_invite_link",
    "scoped_create_join_link",
    "scoped_create_space",
    "scoped_create_space_from_template_plan",
    "space_template_link_fetch",
    "discord_template_preview",
    "discord_template_create",
    "scoped_define_role",
    "scoped_delete_channel",
    "scoped_delete_message",
    "scoped_delete_role",
    "scoped_delete_space",
    "scoped_deny_group_request",
    "scoped_deny_join_request",
    "scoped_edit_message",
    "scoped_export_attachment",
    "scoped_expressions_add",
    "scoped_expressions_item_bytes",
    "scoped_expressions_list",
    "scoped_expressions_remove",
    "scoped_fetch_attachment",
    "scoped_fetch_space_avatar",
    "scoped_fetch_space_banner",
    "scoped_fetch_channel_cover",
    "scoped_fetch_space_sound",
    "scoped_giphy_rating",
    "scoped_giphy_rating_set",
    "scoped_grant_channel_access",
    "scoped_group_action",
    "scoped_group_approved_link_text",
    "scoped_group_call",
    "scoped_group_invite",
    "scoped_join_group_call",
    "scoped_join_link_text",
    "scoped_keep_own_channel_permissions",
    "scoped_kick_member",
    "scoped_leave_space",
    "scoped_mark_channel_read",
    "scoped_mark_space_read",
    "scoped_move_channel",
    "scoped_move_channel_and_sync",
    "scoped_offer_ownership",
    "scoped_pin_message",
    "scoped_channel_threads",
    "scoped_create_thread",
    "scoped_forum_tags",
    "scoped_mark_thread_read",
    "scoped_set_forum_tags",
    "scoped_set_thread_following",
    "scoped_set_thread_hidden_for_me",
    "scoped_sidebar_threads",
    "scoped_start_thread",
    "scoped_thread_messages",
    "scoped_thread_summary",
    "scoped_update_thread",
    "scoped_preview_attachment",
    "scoped_preview_join",
    "scoped_prune_content",
    "scoped_prune_preview",
    "scoped_purge_member",
    "scoped_purge_preview",
    "scoped_redeem_invite_link",
    "scoped_redeem_join_link",
    "scoped_remove_admin",
    "scoped_remove_space_sound",
    "scoped_remove_syncing_space",
    "scoped_rename_category",
    "scoped_rename_space",
    "scoped_replace_channel_access",
    "scoped_request_member_cards",
    "scoped_retry_attachment_wait",
    "scoped_retry_syncing_space",
    "scoped_revoke_channel_access",
    "scoped_revoke_join_link",
    "scoped_search_messages",
    "scoped_search_space_members",
    "scoped_send_attachments",
    "scoped_send_gif",
    "scoped_bot_commands",
    "scoped_send_bot_command",
    "scoped_press_bot_component",
    "scoped_send_message",
    "scoped_send_sticker",
    "scoped_sticker_bytes",
    "scoped_set_category_permission_override",
    "scoped_set_channel_permission_override",
    "scoped_set_history_policy",
    "scoped_set_join_policy",
    "scoped_set_mirror_limit",
    "scoped_set_mirror_space",
    "scoped_set_space_wake_waker",
    "scoped_set_new_member_wait",
    "scoped_set_on_screen",
    "scoped_set_reaction",
    "scoped_create_poll",
    "scoped_set_poll_vote",
    "scoped_end_poll",
    "scoped_set_slow_mode",
    "scoped_set_space_avatar",
    "scoped_set_space_banner",
    "scoped_set_channel_cover",
    "scoped_set_space_relay_trust",
    "scoped_set_space_relays",
    "scoped_set_typing",
    "scoped_set_channel_chat",
    "scoped_set_word_filter",
    "scoped_shared_content",
    "scoped_space_sounds",
    "scoped_sync_channel_permissions",
    "scoped_unassign_role",
    "scoped_unban_member",
    "scoped_unpin_message",
    "scoped_update_channel",
    "scoped_update_group_info",
    "scoped_update_role",
    "scoped_update_session_priorities",
    "scoped_update_space_sound",
    "scoped_voice_join",
    "scoped_voice_mic_test",
    "scoped_voice_select_devices",
    "scoped_voice_set_input_sensitivity",
    "scoped_voice_set_noise_suppression",
    "scoped_voice_set_peer_volume",
    "scoped_voice_set_push_to_talk",
    "scoped_voice_try_another_route",
    "scoped_void_loss",
    "screen_share_ack_frames",
    "screen_share_arm_capture",
    "screen_share_cancel_pick_native",
    "screen_share_change_source_native",
    "screen_share_native_sources",
    "screen_share_open_capture_settings",
    "screen_share_push_frames",
    "screen_share_request_keyframe",
    "screen_share_subscribe",
    "screen_share_set_help_relay",
    "screen_share_set_native_capture",
    "screen_share_set_stream_volume",
    "screen_share_start",
    "screen_share_start_native",
    "screen_share_update",
    "screen_share_update_native",
    "screen_share_open_frames",
    "screen_share_set_subscription",
    "screen_share_answer_draw",
    "screen_share_request_draw",
    "screen_share_send_stroke",
    "screen_share_answer_control",
    "screen_share_request_control",
    "screen_share_send_control_input",
    "screen_share_control_prepare",
    "screen_share_overlay_control",
    "screen_share_overlay_show",
    "screen_share_overlay_draw",
    "send_direct_message",
    "send_direct_poll",
    "set_direct_poll_vote",
    "end_direct_poll",
    "send_dm_poke",
    "send_dm_typing",
    "send_packet",
    "set_account_notice_language",
    "set_account_notice_policy",
    "set_backup_buddies",
    "set_backup_friends_enabled",
    "set_friend_request_sources",
    "set_lock_calls_require_unlock",
    "set_mailbox_settings",
    "set_presence_settings",
    "set_receipt_settings",
    "set_relay_settings",
    "set_start_with_windows",
    "skip_restore_backup_search",
    "soundboard_default_pack",
    "soundboard_favourites",
    "soundboard_play",
    "soundboard_preview",
    "soundboard_preview_source",
    "soundboard_set_favourites",
    "soundboard_set_settings",
    "soundboard_settings",
    "space_join_link_code",
    "space_short_codes",
    "stage_forwarded_attachment",
    "stage_pasted_attachment",
    "stage_restore_account_backup",
    "start_account_restore_empty",
    "start_device_pairing",
    "start_device_pairing_from_code",
    "sticker_catalog_cover",
    "sticker_catalog_fetch",
    "sticker_catalog_install",
    "sticker_pack_copy",
    "sticker_pack_copy_cancel",
    "sticker_pack_copy_progress",
    "sticker_pack_file_close",
    "sticker_pack_file_open",
    "sticker_pack_file_sticker",
    "sticker_pack_forget",
    "sticker_pack_link_preview",
    "sticker_pack_link_sticker",
    "sticker_pack_preview",
    "sticker_pack_publish",
    "sticker_pack_unpublish",
    "storage_compaction_status",
    "submit_private_report",
    "test_mailbox",
    "test_relay",
    "unblock_contact",
    "update_content_resource_settings",
    "storage_delete",
    "storage_yapp_delete",
    "storage_unshare",
    "storage_prune",
    "set_dm_poke_muted",
    "set_poke_receive",
    "swarm_poke_flood",
    "swarm_poke_forced",
    "swarm_poke_stats",
    "dm_poke_settings",
    "dm_poke_state",
    "update_profile",
    "use_default_server",
    "my_yapps_add_catalog",
    "my_yapps_add_file",
    "my_yapps_bundle",
    "webxdc_bundle_setup",
    "my_yapps_link_add",
    "my_yapps_link_preview",
    "my_yapps_list",
    "my_yapps_remove",
    "my_yapps_save_instance",
    "my_yapps_update",
    "friend_safety_words",
    "set_friend_safety_verified",
    "webxdc_manifest",
    "webxdc_icon",
    "webxdc_permissions",
    "webxdc_permission_answer",
    "yapp_notifications_setting",
    "yapp_notifications_set_enabled",
    "webxdc_import_answer",
    "webxdc_catalog_fetch",
    "webxdc_e2e_deliver_update",
    "webxdc_e2e_native_windows",
    "webxdc_e2e_forget_instance",
    "webxdc_e2e_open_hostile",
    "webxdc_e2e_probe_snapshot",
    "webxdc_e2e_probe_proxy",
    "webxdc_e2e_updates",
    "webxdc_e2e_write_report",
    "webxdc_open",
    "webxdc_video_event",
    "webxdc_remove_instance",
    "webxdc_compact_room",
    "webxdc_send_instance",
    "webxdc_instances",
    "my_yapp_sessions",
    "webxdc_instance",
    "webxdc_channel_instance",
    "webxdc_send_channel_instance",
    "webxdc_app_room",
    "webxdc_set_channel_app",
    "activity_catalog",
    "activity_status",
    "activity_status_stop",
    "activity_status_tick",
    "get_activity_settings",
    "set_activity_settings",
];

/// `handler` behind the lock guard.
pub(crate) fn guarded<R: Runtime>(
    handler: impl Fn(Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        if !ALLOWED_WHILE_LOCKED.contains(&invoke.message.command())
            && crate::account_host::current(invoke.message.webview().app_handle())
                .is_some_and(|state| state.app_ui_locked())
        {
            invoke
                .resolver
                .reject(CommandError::from(DesktopStateError::AppLock(
                    AppLockErrorKind::Locked,
                )));
            return true;
        }
        handler(invoke)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The command names inside `tauri::generate_handler![...]` in `lib.rs`.
    fn registered() -> BTreeSet<String> {
        let source = include_str!("lib.rs");
        let start = source
            .find("generate_handler![")
            .expect("lib.rs registers its commands");
        let body = &source[start + "generate_handler![".len()..];
        let body = body
            .lines()
            .take_while(|line| line.trim() != "],")
            .collect::<Vec<_>>()
            .join("\n");
        body.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//") && !line.starts_with('#'))
            .map(|line| {
                let path = line.trim_end_matches(',');
                path.rsplit("::").next().unwrap_or(path).to_owned()
            })
            .collect()
    }

    #[test]
    fn every_registered_command_is_classified_exactly_once() {
        let registered = registered();
        assert!(registered.len() > 300, "the parse found the list");
        let allowed: BTreeSet<_> = ALLOWED_WHILE_LOCKED
            .iter()
            .map(|c| (*c).to_owned())
            .collect();
        let refused: BTreeSet<_> = REFUSED_WHILE_LOCKED
            .iter()
            .map(|c| (*c).to_owned())
            .collect();
        assert_eq!(
            allowed.len(),
            ALLOWED_WHILE_LOCKED.len(),
            "an allowed name repeats"
        );
        assert_eq!(
            refused.len(),
            REFUSED_WHILE_LOCKED.len(),
            "a refused name repeats"
        );
        let both: Vec<_> = allowed.intersection(&refused).collect();
        assert!(both.is_empty(), "in both lists: {both:?}");
        let unclassified: Vec<_> = registered
            .iter()
            .filter(|c| !allowed.contains(*c) && !refused.contains(*c))
            .collect();
        assert!(unclassified.is_empty(), "classify these: {unclassified:?}");
        let unknown: Vec<_> = allowed
            .union(&refused)
            .filter(|c| !registered.contains(*c))
            .collect();
        assert!(unknown.is_empty(), "not registered: {unknown:?}");
    }

    #[test]
    fn the_lock_screen_can_always_unlock() {
        for command in [
            "app_unlock",
            "app_unlock_biometric",
            "app_password_status",
            "get_app_snapshot",
            "dm_call_decline",
            "dm_call_hang_up",
            "scoped_voice_leave",
        ] {
            assert!(ALLOWED_WHILE_LOCKED.contains(&command), "{command}");
        }
        for command in [
            "send_direct_message",
            "screen_share_push_frames",
            "screen_share_ack_frames",
            "scoped_kick_member",
            "scoped_ban_member",
        ] {
            assert!(!ALLOWED_WHILE_LOCKED.contains(&command), "{command}");
        }
    }

    /// Soundboard S4 (2026-11-18 design, 7.1): a locked app plays and previews no sound (a play
    /// sends content, a preview opens audio) and neither manages nor reads sound packs, settings
    /// or favourites.
    #[test]
    fn soundboard_commands_are_refused_while_locked() {
        for command in [
            "soundboard_default_pack",
            "scoped_space_sounds",
            "scoped_add_space_sound",
            "scoped_update_space_sound",
            "scoped_remove_space_sound",
            "scoped_fetch_space_sound",
            "soundboard_settings",
            "soundboard_set_settings",
            "soundboard_favourites",
            "soundboard_set_favourites",
            "soundboard_play",
            "soundboard_preview",
            "soundboard_preview_source",
        ] {
            assert!(REFUSED_WHILE_LOCKED.contains(&command), "{command}");
            assert!(!ALLOWED_WHILE_LOCKED.contains(&command), "{command}");
        }
        // Stopping a preview only silences this device, so a lock never
        // keeps one playing.
        assert!(ALLOWED_WHILE_LOCKED.contains(&"soundboard_stop_preview"));
    }

    /// A locked app changes no Space rule and neither changes, uses nor sends the stored GIF
    /// provider key; only whether a key is set stays readable.
    #[test]
    fn rule_and_provider_key_commands_are_refused_while_locked() {
        for command in [
            "scoped_set_automod",
            "scoped_set_word_filter",
            "gif_provider_key_set",
            "gif_provider_key_clear",
            "gif_provider_key_test",
            "gif_provider_page",
        ] {
            assert!(REFUSED_WHILE_LOCKED.contains(&command), "{command}");
            assert!(!ALLOWED_WHILE_LOCKED.contains(&command), "{command}");
        }
    }

    /// H5: a locked app publishes no friend invite: asking for the short or the permanent friend
    /// code may make one and always publishes a fresh invite under it. Only the local read of the
    /// code already made stays allowed (the hidden identity strip); the republisher keeps live
    /// codes resolvable on its own.
    #[test]
    fn friend_code_publication_is_refused_while_locked() {
        for command in ["friend_short_code", "permanent_friend_code"] {
            assert!(REFUSED_WHILE_LOCKED.contains(&command), "{command}");
            assert!(!ALLOWED_WHILE_LOCKED.contains(&command), "{command}");
        }
        assert!(ALLOWED_WHILE_LOCKED.contains(&"current_friend_short_code"));
    }

    /// DI-9: no write is allowed while the app is locked.
    #[test]
    fn group_settings_and_yapp_quota_writes_are_refused_while_locked() {
        for command in ["scoped_group_settings", "answer_yapp_storage_quota"] {
            assert!(
                !ALLOWED_WHILE_LOCKED.contains(&command),
                "{command} is allowed while locked"
            );
            assert!(REFUSED_WHILE_LOCKED.contains(&command), "{command}");
        }
    }
}
