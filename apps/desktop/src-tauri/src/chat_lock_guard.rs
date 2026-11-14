//! #173: one guard at the command boundary for the chat lock. While the Locked chats session is
//! closed, a command that names a locked chat is refused with `chat_locked` before its handler
//! runs, whatever the renderer asks. Reads that must keep working for notification and unread
//! counting are [`REDACTED`]: their handlers run and remove a locked chat's content themselves.
//! [`PASSIVE`] commands carry no content and must work in the background (call controls,
//! cancellations and send-queue bookkeeping). Every registered command is in exactly one class;
//! the test below fails a new command until someone classifies it.

use tauri::{Manager, Runtime, ipc::Invoke, ipc::InvokeBody};

use hub_store::ChatLockKind;
use serde_json::Value;

use hub_store::ChatLockTarget;

use crate::commands::CommandError;
use crate::state::DesktopState;

/// Where a target command names its chat in the invoke payload.
pub(crate) enum TargetSpec {
    /// One payload field.
    Field(&'static str, ChatLockKind),
    /// A typed target object (`kind`: `directMessage` or `spaceChannel`).
    Typed(&'static str),
}

const DM: ChatLockKind = ChatLockKind::Dm;
const ROOM: ChatLockKind = ChatLockKind::Room;

/// Commands that name a locked chat and must be refused while the session is closed.
pub(crate) const TARGETS: &[(&str, TargetSpec)] = &[
    (
        "get_message_deliveries",
        TargetSpec::Field("peerAccountId", DM),
    ),
    ("send_packet", TargetSpec::Field("peerAccountId", DM)),
    (
        "send_direct_message",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "edit_direct_message",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "react_to_direct_message",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "delete_direct_message",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "mark_conversation_read",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "clear_conversation_history",
        TargetSpec::Field("peerAccountId", DM),
    ),
    ("send_dm_typing", TargetSpec::Field("peerAccountId", DM)),
    (
        "pick_dm_attachments",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "add_dropped_dm_attachments",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "dm_send_attachments",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "dm_fetch_attachment",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "dm_export_attachment",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "dm_preview_attachment",
        TargetSpec::Field("peerAccountId", DM),
    ),
    ("dm_shared_content", TargetSpec::Field("peerAccountId", DM)),
    ("retry_delivery", TargetSpec::Field("peerAccountId", DM)),
    ("dm_call_start", TargetSpec::Field("peerAccountId", DM)),
    (
        "attachment_selection_thumbnail",
        TargetSpec::Typed("target"),
    ),
    (
        "attachment_selection_image_preview",
        TargetSpec::Typed("target"),
    ),
    (
        "attachment_selection_unstrippable_photos",
        TargetSpec::Typed("target"),
    ),
    ("attachment_stored_thumbnail", TargetSpec::Typed("target")),
    (
        "attachment_stored_image_preview",
        TargetSpec::Typed("target"),
    ),
    ("attachment_content_safety", TargetSpec::Typed("target")),
    ("pick_space_attachments", TargetSpec::Field("spaceId", ROOM)),
    (
        "add_dropped_space_attachments",
        TargetSpec::Field("spaceId", ROOM),
    ),
    ("scoped_send_message", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_edit_message", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_delete_message", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_set_reaction", TargetSpec::Field("spaceId", ROOM)),
    (
        "scoped_mark_channel_read",
        TargetSpec::Field("spaceId", ROOM),
    ),
    ("scoped_mark_space_read", TargetSpec::Field("spaceId", ROOM)),
    (
        "scoped_channel_read_marker",
        TargetSpec::Field("spaceId", ROOM),
    ),
    ("scoped_set_typing", TargetSpec::Field("spaceId", ROOM)),
    (
        "scoped_send_attachments",
        TargetSpec::Field("spaceId", ROOM),
    ),
    (
        "scoped_fetch_attachment",
        TargetSpec::Field("spaceId", ROOM),
    ),
    (
        "scoped_retry_attachment_wait",
        TargetSpec::Field("spaceId", ROOM),
    ),
    (
        "scoped_export_attachment",
        TargetSpec::Field("spaceId", ROOM),
    ),
    (
        "scoped_preview_attachment",
        TargetSpec::Field("spaceId", ROOM),
    ),
    ("scoped_shared_content", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_pinned_messages", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_pin_message", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_unpin_message", TargetSpec::Field("spaceId", ROOM)),
    (
        "scoped_message_reactors",
        TargetSpec::Field("spaceId", ROOM),
    ),
    ("scoped_group_info", TargetSpec::Field("groupId", ROOM)),
    ("scoped_group_members", TargetSpec::Field("groupId", ROOM)),
    ("scoped_group_settings", TargetSpec::Field("groupId", ROOM)),
    ("scoped_group_action", TargetSpec::Field("groupId", ROOM)),
    ("scoped_group_invite", TargetSpec::Field("groupId", ROOM)),
    (
        "scoped_update_group_info",
        TargetSpec::Field("groupId", ROOM),
    ),
    ("scoped_join_group_call", TargetSpec::Field("groupId", ROOM)),
    ("scoped_group_call", TargetSpec::Field("groupId", ROOM)),
    ("scoped_group_approvals", TargetSpec::Field("groupId", ROOM)),
    (
        "scoped_approve_group_request",
        TargetSpec::Field("groupId", ROOM),
    ),
    (
        "scoped_deny_group_request",
        TargetSpec::Field("groupId", ROOM),
    ),
    (
        "scoped_group_approved_link_text",
        TargetSpec::Field("groupId", ROOM),
    ),
    ("scoped_voice_join", TargetSpec::Field("spaceId", ROOM)),
];

/// Commands whose handler runs and removes a locked chat's content itself.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const REDACTED: &[&str] = &[
    "dm_call_log",
    "get_activity_page",
    "get_conversation_page",
    "get_conversation_page_around",
    "get_conversation_placeholders",
    "get_dm_summary_pages",
    "get_recent_activity",
    "scoped_channel_messages",
    "scoped_channel_messages_around",
    "scoped_groups_page",
    "scoped_list_groups",
    "scoped_search_messages",
    "show_system_notification",
];

/// Commands allowed for a locked chat: no content, and they must work in the background.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const PASSIVE: &[&str] = &[
    "cancel_delivery",
    "cancel_link_image",
    "dm_call_accept",
    "dm_call_decline",
    "dm_call_hang_up",
    "dm_call_set_flags",
    "dm_call_speakers",
    "dm_call_state",
    "dm_cancel_attachment_fetch",
    "pending_sends_discard",
    "pending_sends_list",
    "pending_sends_mark",
    "pending_sends_put",
    "push_wake",
    "scoped_cancel_attachment_fetch",
    "scoped_cancel_attachment_wait",
    "scoped_decline_group_call",
    "scoped_group_call_attention",
    "scoped_voice_leave",
    "scoped_voice_set_flags",
    "scoped_voice_set_peer_volume",
    "scoped_voice_set_push_to_talk",
    "scoped_voice_set_transmit",
    "scoped_voice_set_video",
    "scoped_voice_speakers",
    "scoped_voice_try_another_route",
];

/// Every other registered command: it names no chat target.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const FREE: &[&str] = &[
    "abandon_account_restore",
    "accept_contact",
    "account_backup_status",
    "acknowledge_startup_store_notice",
    "app_lock",
    "app_password_remove",
    "app_password_set",
    "app_password_status",
    "app_unlock",
    "app_unlock_biometric",
    "apply_server_link",
    "approve_pairing",
    "ask_friend_for_restore_backup",
    "attachment_download_progress",
    "attachment_reveal_saved",
    "back_up_to_buddies",
    "biometric_unlock_disable",
    "biometric_unlock_enable",
    "block_contact",
    "cancel_device_pairing",
    "cancel_update",
    "chat_lock_close",
    "chat_lock_open",
    "chat_lock_open_with_code",
    "chat_lock_reset_code",
    "chat_lock_set",
    "chat_lock_set_code",
    "chat_lock_set_entry_hidden",
    "chat_lock_status",
    "check_mailbox_change",
    "clear_content_cache",
    "clear_system_notifications",
    "confirm_account_backup",
    "confirm_mailbox_change",
    "confirm_restore_backup",
    "connection_privacy_get",
    "connection_privacy_set",
    "contact_presence",
    "content_cache_usage",
    "count_device_messages",
    "create_account",
    "create_space_short_code",
    "current_device_revocation",
    "current_friend_short_code",
    "deadhand_panic",
    "deadhand_set_duress",
    "deadhand_set_inactivity",
    "deadhand_set_panic",
    "deadhand_status",
    "decline_friend_backup",
    "delete_device_messages",
    "diagnostics_archive",
    "discard_dm_attachment_selection",
    "discard_space_attachment_selection",
    "download_update",
    "enable_device_admin",
    "export_account_backup",
    "export_logs",
    "fetch_link_image",
    "fetch_link_media",
    "fetch_link_metadata",
    "finish_account_backup_import",
    "friend_request_sources",
    "friend_short_code",
    "get_account_sync_diagnostic",
    "get_app_health",
    "get_app_snapshot",
    "get_connected_peers",
    "get_content_resource_settings",
    "get_desktop_build_provenance",
    "get_dm_history_sync_status",
    "get_network_diagnostic",
    "get_presence_settings",
    "get_start_with_windows",
    "get_startup_phase",
    "get_startup_store_notice",
    "ignore_contact",
    "import_account",
    "import_account_backup",
    "install_update",
    "join_space_by_code",
    "keep_unused_device",
    "link_previews_get",
    "link_previews_set",
    "link_video_browser_required",
    "lock_settings_status",
    "log_notification_gate",
    "mailbox_settings",
    "merge_friend_backup",
    "message_clock_notice",
    "mobile_audio_set_speaker",
    "mobile_audio_state",
    "move_data_aside_and_restart",
    "permanent_friend_code",
    "persist_backup_preferences",
    "prepare_friend_invite",
    "preview_content_resource_settings",
    "private_report_facts",
    "private_reports",
    "profile_avatar",
    "push_settings_get",
    "push_settings_set",
    "push_token_updated",
    "read_server_link",
    "recovery_clipboard_copy",
    "recovery_words_available",
    "relay_settings",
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
    "restore_backup_available",
    "restore_backup_search",
    "restore_device_review",
    "resume_account_backup",
    "resume_account_backup_import",
    "resume_device_pairing",
    "retry_startup_open",
    "reveal_main_window",
    "reveal_recovery_words",
    "revoke_device",
    "revoke_space_short_code",
    "rotate_friend_short_code",
    "rotate_permanent_friend_code",
    "runtime_e2e_drop_files",
    "runtime_e2e_set_backup_path",
    "save_logs",
    "save_recovery_words",
    "scoped_accept_ownership",
    "scoped_appoint_admin",
    "scoped_approve_join_request",
    "scoped_approve_message",
    "scoped_archive_category",
    "scoped_assign_role",
    "scoped_ban_member",
    "scoped_cancel_invite",
    "scoped_cancel_pending_join",
    "scoped_category_permissions",
    "scoped_channel_access",
    "scoped_channel_permissions",
    "scoped_channel_typers",
    "scoped_check_outgoing_text",
    "scoped_choose_join_history",
    "scoped_clear_space_avatar",
    "scoped_close_ownership_offer",
    "scoped_create_category",
    "scoped_create_channel",
    "scoped_create_group",
    "scoped_create_group_link",
    "scoped_create_invite_link",
    "scoped_create_join_link",
    "scoped_create_space",
    "scoped_cut_member_use",
    "scoped_define_role",
    "scoped_delete_channel",
    "scoped_delete_role",
    "scoped_delete_space",
    "scoped_deny_join_request",
    "scoped_fetch_space_avatar",
    "scoped_grant_channel_access",
    "scoped_held_messages",
    "scoped_history_policy",
    "scoped_join_guard",
    "scoped_join_link_text",
    "scoped_join_links",
    "scoped_join_policy",
    "scoped_join_request_counts",
    "scoped_keep_own_channel_permissions",
    "scoped_kick_member",
    "scoped_leave_space",
    "scoped_list_spaces",
    "scoped_member_photo",
    "scoped_mirror_spaces",
    "scoped_moderation_log",
    "scoped_move_channel",
    "scoped_move_channel_and_sync",
    "scoped_offer_ownership",
    "scoped_pending_join_requests",
    "scoped_pending_joins",
    "scoped_preview_join",
    "scoped_prune_content",
    "scoped_prune_preview",
    "scoped_purge_member",
    "scoped_purge_preview",
    "scoped_redeem_invite_link",
    "scoped_redeem_join_link",
    "scoped_remove_admin",
    "scoped_remove_syncing_space",
    "scoped_rename_category",
    "scoped_rename_space",
    "scoped_replace_channel_access",
    "scoped_request_member_cards",
    "scoped_retry_syncing_space",
    "scoped_revoke_channel_access",
    "scoped_revoke_join_link",
    "scoped_search_space_members",
    "scoped_send_pacing",
    "scoped_set_category_permission_override",
    "scoped_set_channel_permission_override",
    "scoped_set_history_policy",
    "scoped_set_join_policy",
    "scoped_set_mirror_limit",
    "scoped_set_mirror_space",
    "scoped_set_new_member_wait",
    "scoped_set_on_screen",
    "scoped_set_slow_mode",
    "scoped_set_space_avatar",
    "scoped_set_space_relay_trust",
    "scoped_set_space_relays",
    "scoped_set_word_filter",
    "scoped_shared_spaces",
    "scoped_space_avatar_image",
    "scoped_space_bans",
    "scoped_space_channels",
    "scoped_space_members_by_id",
    "scoped_space_members_page",
    "scoped_space_moderation",
    "scoped_space_presence",
    "scoped_space_relays",
    "scoped_space_roles",
    "scoped_spaces_dashboard",
    "scoped_sync_channel_permissions",
    "scoped_targeted_invites",
    "scoped_unassign_role",
    "scoped_unban_member",
    "scoped_update_channel",
    "scoped_update_role",
    "scoped_update_session_priorities",
    "scoped_voice_devices",
    "scoped_voice_mic_test",
    "scoped_voice_participants",
    "scoped_voice_peer_volumes",
    "scoped_voice_select_devices",
    "scoped_voice_set_input_sensitivity",
    "scoped_voice_set_noise_suppression",
    "scoped_voice_state",
    "scoped_word_filter",
    "screen_share_ack_frames",
    "screen_share_arm_capture",
    "screen_share_cancel_pick_native",
    "screen_share_change_source_native",
    "screen_share_disarm_capture",
    "screen_share_open_capture_settings",
    "screen_share_prepare_cameras",
    "screen_share_push_frame",
    "screen_share_report_decoder",
    "screen_share_request_keyframe",
    "screen_share_set_help_relay",
    "screen_share_set_stream_volume",
    "screen_share_settings",
    "screen_share_start",
    "screen_share_start_native",
    "screen_share_state",
    "screen_share_stop",
    "screen_share_stop_watches",
    "screen_share_streamers",
    "screen_share_unwatch",
    "screen_share_update",
    "screen_share_update_native",
    "screen_share_watch",
    "screen_share_watch_video",
    "set_background_notify_policy",
    "set_backup_buddies",
    "set_backup_friends_enabled",
    "set_friend_request_sources",
    "set_lock_calls_require_unlock",
    "set_mailbox_settings",
    "set_main_window_background",
    "set_presence_settings",
    "set_relay_settings",
    "set_start_with_windows",
    "set_tray_locale",
    "skip_restore_backup_search",
    "space_join_link_code",
    "space_short_codes",
    "stage_pasted_attachment",
    "stage_restore_account_backup",
    "start_account_restore_empty",
    "start_device_pairing",
    "storage_compaction_status",
    "submit_private_report",
    "summon_main_window",
    "test_mailbox",
    "test_relay",
    "unblock_contact",
    "update_configuration",
    "update_content_resource_settings",
    "update_profile",
    "use_default_server",
    "voice_devices_changed",
];

/// `handler` behind the chat-lock guard.
pub(crate) fn guarded<R: Runtime>(
    handler: impl Fn(Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        let webview = invoke.message.webview();
        let Some(state) = webview.try_state::<DesktopState>() else {
            return handler(invoke);
        };
        if let Some(spec) = TARGETS
            .iter()
            .find(|(name, _)| *name == invoke.message.command())
            .map(|(_, spec)| spec)
            && refuses(&state, spec, invoke.message.payload())
        {
            invoke
                .resolver
                .reject(CommandError::from_code("chat_locked"));
            return true;
        }
        // Any command that reaches the host while the Locked view is open counts as input.
        state.chat_lock_note_activity();
        handler(invoke)
    }
}

/// Whether `spec`'s target is locked and the session is closed: the guard's one question.
pub(crate) fn refuses(state: &DesktopState, spec: &TargetSpec, payload: &InvokeBody) -> bool {
    target_from_payload(spec, payload).is_some_and(|target| state.chat_lock_blocks(target))
}

fn target_from_payload(spec: &TargetSpec, payload: &InvokeBody) -> Option<ChatLockTarget> {
    let InvokeBody::Json(Value::Object(payload)) = payload else {
        return None;
    };
    match spec {
        TargetSpec::Field(key, kind) => payload
            .get(*key)
            .and_then(|value| target_from_value(value, *kind)),
        TargetSpec::Typed(key) => {
            let target = payload.get(*key)?;
            match target.get("kind")?.as_str()? {
                "directMessage" => target
                    .get("peerAccountId")
                    .and_then(|value| target_from_value(value, DM)),
                "spaceChannel" => target
                    .get("spaceId")
                    .and_then(|value| target_from_value(value, ROOM)),
                _ => None,
            }
        }
    }
}

fn target_from_value(value: &Value, kind: ChatLockKind) -> Option<ChatLockTarget> {
    let id = value.as_str()?;
    let bytes = data_encoding::HEXLOWER.decode(id.as_bytes()).ok()?;
    let bytes: [u8; 32] = bytes.try_into().ok()?;
    if crate::state::encode_id(&bytes) != id {
        return None;
    }
    Some(match kind {
        ChatLockKind::Dm => ChatLockTarget::dm(hub_core::ids::AccountId::from_bytes(bytes)),
        ChatLockKind::Room => ChatLockTarget::room(hub_core::ids::RoomId::from_bytes(bytes)),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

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
        let targets: BTreeSet<_> = TARGETS.iter().map(|(name, _)| (*name).to_owned()).collect();
        let redacted: BTreeSet<_> = REDACTED.iter().map(|name| (*name).to_owned()).collect();
        let passive: BTreeSet<_> = PASSIVE.iter().map(|name| (*name).to_owned()).collect();
        let free: BTreeSet<_> = FREE.iter().map(|name| (*name).to_owned()).collect();
        for (class, list) in [
            ("targets", TARGETS.len()),
            ("redacted", REDACTED.len()),
            ("passive", PASSIVE.len()),
            ("free", FREE.len()),
        ] {
            let set = match class {
                "targets" => targets.len(),
                "redacted" => redacted.len(),
                "passive" => passive.len(),
                _ => free.len(),
            };
            assert_eq!(set, list, "a {class} name repeats");
        }
        let classes = [&targets, &redacted, &passive, &free];
        for (index, left) in classes.iter().enumerate() {
            for right in &classes[index + 1..] {
                let both: Vec<_> = left.intersection(right).collect();
                assert!(both.is_empty(), "in two classes: {both:?}");
            }
        }
        let classified: BTreeSet<_> = classes
            .iter()
            .flat_map(|class| class.iter().cloned())
            .collect();
        let unclassified: Vec<_> = registered.difference(&classified).collect();
        assert!(unclassified.is_empty(), "classify these: {unclassified:?}");
        let unknown: Vec<_> = classified.difference(&registered).collect();
        assert!(unknown.is_empty(), "not registered: {unknown:?}");
    }

    fn payload_for(spec: &TargetSpec, dm: &str, room: &str) -> InvokeBody {
        let body = match spec {
            TargetSpec::Field(key, ChatLockKind::Dm) => serde_json::json!({ *key: dm }),
            TargetSpec::Field(key, ChatLockKind::Room) => serde_json::json!({ *key: room }),
            TargetSpec::Typed(key) => {
                serde_json::json!({ *key: {
                    "kind": "directMessage", "peerAccountId": dm
                }})
            }
        };
        InvokeBody::Json(body)
    }

    #[tokio::test]
    async fn a_locked_target_is_refused_until_the_session_opens() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state.chat_lock_set_session_for_test(true);
        let gate = crate::state::ChatLockGate {
            password: None,
            use_password: true,
            reason: String::new(),
        };
        state
            .chat_lock_set(
                &format!("dm:{}", crate::state::encode_id(&[7; 32])),
                true,
                crate::state::ChatLockGate {
                    password: None,
                    use_password: true,
                    reason: String::new(),
                },
            )
            .await
            .unwrap();
        state
            .chat_lock_set(
                &format!("group:{}", crate::state::encode_id(&[8; 32])),
                true,
                gate,
            )
            .await
            .unwrap();
        state.chat_lock_set_session_for_test(false);
        let dm_hex = crate::state::encode_id(&[7; 32]);
        let room_hex = crate::state::encode_id(&[8; 32]);
        for (name, spec) in TARGETS {
            let body = payload_for(spec, &dm_hex, &room_hex);
            assert!(refuses(&state, spec, &body), "{name} must be refused");
        }
        // A typed target names its kind, so the same direct payload also refuses.
        assert!(refuses(
            &state,
            &TargetSpec::Typed("target"),
            &payload_for(&TargetSpec::Typed("target"), &dm_hex, &room_hex)
        ));
        state.chat_lock_set_session_for_test(true);
        for (name, spec) in TARGETS {
            let body = payload_for(spec, &dm_hex, &room_hex);
            assert!(!refuses(&state, spec, &body), "{name} must run while open");
        }
    }

    #[test]
    fn a_target_payload_names_a_chat_and_a_typed_target_keeps_its_kind() {
        let dm = crate::state::encode_id(&[7; 32]);
        let payload = serde_json::json!({ "peerAccountId": dm, "target": {
            "kind": "directMessage", "peerAccountId": dm
        }});
        let body = InvokeBody::Json(payload);
        let field = target_from_payload(&TargetSpec::Field("peerAccountId", DM), &body)
            .expect("the peer field names a chat");
        let typed =
            target_from_payload(&TargetSpec::Typed("target"), &body).expect("the typed target");
        assert_eq!(field, typed);
        assert_eq!(field.kind(), ChatLockKind::Dm);
        let room = crate::state::encode_id(&[8; 32]);
        let payload = serde_json::json!({ "target": {
            "kind": "spaceChannel", "spaceId": room, "channelId": crate::state::encode_id(&[9; 32])
        }});
        assert_eq!(
            target_from_payload(&TargetSpec::Typed("target"), &InvokeBody::Json(payload))
                .expect("the channel target")
                .kind(),
            ChatLockKind::Room
        );
    }
}
