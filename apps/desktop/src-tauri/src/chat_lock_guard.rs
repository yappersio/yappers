//! #173: one guard at the command boundary for the chat lock. While the Locked chats session is
//! closed, a command that names a locked chat is refused with `chat_locked` before its handler
//! runs, whatever the renderer asks. Reads that must keep working for notification and unread
//! counting are [`REDACTED`]: their handlers run and remove a locked chat's content themselves.
//! [`PASSIVE`] commands carry no content and must work in the background (call controls,
//! cancellations and send-queue bookkeeping). Every registered command is in exactly one class;
//! the test below fails a new command until someone classifies it.

use tauri::{Manager, Runtime, http::HeaderMap, ipc::Invoke, ipc::InvokeBody};

use hub_store::ChatLockKind;
use serde_json::Value;

use hub_store::ChatLockTarget;

use crate::command_error::CommandError;
use crate::state::DesktopState;

/// Where a target command names its chat in the invoke payload.
pub(crate) enum TargetSpec {
    /// One payload field.
    Field(&'static str, ChatLockKind),
    /// A typed target object (`kind`: `directMessage` or `spaceChannel`).
    Typed(&'static str),
    /// A field inside a command's input object.
    Nested(&'static str, &'static str, ChatLockKind),
    /// A binary command whose metadata object holds `request` with the target field. The guard
    /// fails closed when either object (or the target) cannot be resolved.
    BinaryNested(&'static str, &'static str, ChatLockKind),
    /// A download selector: `{"dm":[peer, ..]}` or `{"space":[room, ..]}`, each id raw bytes.
    Download(&'static str),
    /// A paste's piece header (`x-yappers-paste`, or the JSON `header` on Android), parsed the
    /// way the command parses it: its `target` names the DM or the Space.
    PasteHeader,
}

const DM: ChatLockKind = ChatLockKind::Dm;
const ROOM: ChatLockKind = ChatLockKind::Room;

/// Commands that name a locked chat and must be refused while the session is closed.
pub(crate) const TARGETS: &[(&str, TargetSpec)] = &[
    (
        "get_message_deliveries",
        TargetSpec::Field("peerAccountId", DM),
    ),
    ("remove_download", TargetSpec::Download("target")),
    ("stage_pasted_attachment", TargetSpec::PasteHeader),
    ("stage_forwarded_attachment", TargetSpec::Typed("source")),
    ("send_packet", TargetSpec::Field("peerAccountId", DM)),
    (
        "send_direct_message",
        TargetSpec::Field("peerAccountId", DM),
    ),
    ("dm_send_gif", TargetSpec::Field("peerAccountId", DM)),
    ("dm_send_sticker", TargetSpec::Field("peerAccountId", DM)),
    ("dm_sticker_bytes", TargetSpec::Field("peerAccountId", DM)),
    (
        "edit_direct_message",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "react_to_direct_message",
        TargetSpec::Field("peerAccountId", DM),
    ),
    ("send_direct_poll", TargetSpec::Field("peerAccountId", DM)),
    ("direct_poll_voters", TargetSpec::Field("peerAccountId", DM)),
    (
        "set_direct_poll_vote",
        TargetSpec::Field("peerAccountId", DM),
    ),
    ("end_direct_poll", TargetSpec::Field("peerAccountId", DM)),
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
    ("send_dm_poke", TargetSpec::Field("peerAccountId", DM)),
    ("send_dm_typing", TargetSpec::Field("peerAccountId", DM)),
    ("dm_poke_state", TargetSpec::Field("peerAccountId", DM)),
    ("set_dm_poke_muted", TargetSpec::Field("peerAccountId", DM)),
    ("swarm_poke_forced", TargetSpec::Field("peerAccountId", DM)),
    ("swarm_poke_flood", TargetSpec::Field("peerAccountId", DM)),
    ("swarm_poke_stats", TargetSpec::Field("peerAccountId", DM)),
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
        "webxdc_send_instance",
        TargetSpec::BinaryNested("request", "peerAccountId", DM),
    ),
    (
        "webxdc_send_channel_instance",
        TargetSpec::BinaryNested("request", "roomId", ROOM),
    ),
    (
        "webxdc_channel_instance",
        TargetSpec::Nested("request", "roomId", ROOM),
    ),
    (
        "webxdc_app_room",
        TargetSpec::Nested("request", "roomId", ROOM),
    ),
    (
        "webxdc_set_channel_app",
        TargetSpec::BinaryNested("request", "roomId", ROOM),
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
    (
        "dm_history_share_state",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "dm_history_share_ask",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "dm_history_share_cancel",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "dm_history_share_approve",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "dm_history_share_decline",
        TargetSpec::Field("peerAccountId", DM),
    ),
    (
        "dm_history_share_stop",
        TargetSpec::Field("peerAccountId", DM),
    ),
    ("pin_direct_message", TargetSpec::Field("peerAccountId", DM)),
    (
        "pinned_direct_messages",
        TargetSpec::Field("peerAccountId", DM),
    ),
    ("retry_delivery", TargetSpec::Field("peerAccountId", DM)),
    ("dm_call_start", TargetSpec::Field("peerAccountId", DM)),
    (
        "attachment_selection_thumbnail",
        TargetSpec::Typed("target"),
    ),
    (
        "attachment_selection_video_source",
        TargetSpec::Typed("target"),
    ),
    (
        "attachment_selection_image_preview",
        TargetSpec::Typed("target"),
    ),
    (
        "attachment_selection_unstrippable",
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
    ("scoped_send_gif", TargetSpec::Field("spaceId", ROOM)),
    (
        "scoped_send_bot_command",
        TargetSpec::Field("spaceId", ROOM),
    ),
    (
        "scoped_press_bot_component",
        TargetSpec::Field("spaceId", ROOM),
    ),
    ("scoped_send_sticker", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_sticker_bytes", TargetSpec::Field("spaceId", ROOM)),
    (
        "scoped_expressions_list",
        TargetSpec::Field("spaceId", ROOM),
    ),
    (
        "scoped_expressions_item_bytes",
        TargetSpec::Field("spaceId", ROOM),
    ),
    ("scoped_expressions_add", TargetSpec::Field("spaceId", ROOM)),
    (
        "scoped_expressions_remove",
        TargetSpec::Field("spaceId", ROOM),
    ),
    ("scoped_giphy_rating", TargetSpec::Field("spaceId", ROOM)),
    (
        "scoped_giphy_rating_set",
        TargetSpec::Field("spaceId", ROOM),
    ),
    ("scoped_edit_message", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_delete_message", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_set_reaction", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_create_poll", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_set_poll_vote", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_poll_voters", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_end_poll", TargetSpec::Field("spaceId", ROOM)),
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
    ("scoped_channel_threads", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_create_thread", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_forum_tags", TargetSpec::Field("spaceId", ROOM)),
    (
        "scoped_mark_thread_read",
        TargetSpec::Field("spaceId", ROOM),
    ),
    ("scoped_set_forum_tags", TargetSpec::Field("spaceId", ROOM)),
    (
        "scoped_set_thread_following",
        TargetSpec::Field("spaceId", ROOM),
    ),
    (
        "scoped_set_thread_hidden_for_me",
        TargetSpec::Field("spaceId", ROOM),
    ),
    ("scoped_sidebar_threads", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_start_thread", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_thread_messages", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_thread_summary", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_update_thread", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_unpin_message", TargetSpec::Field("spaceId", ROOM)),
    (
        "scoped_message_reactors",
        TargetSpec::Field("spaceId", ROOM),
    ),
    ("scoped_group_info", TargetSpec::Field("groupId", ROOM)),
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
    ("scoped_voice_join", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_held_messages", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_approve_message", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_moderation_log", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_prune_preview", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_prune_content", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_purge_preview", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_purge_member", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_ban_member", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_mass_deny", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_time_out_member", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_delete_channel", TargetSpec::Field("spaceId", ROOM)),
    ("scoped_delete_space", TargetSpec::Field("spaceId", ROOM)),
    ("private_report_facts", TargetSpec::Field("spaceId", ROOM)),
    ("private_reports", TargetSpec::Field("spaceId", ROOM)),
    ("resolve_private_report", TargetSpec::Field("spaceId", ROOM)),
    (
        "submit_private_report",
        TargetSpec::Nested("input", "spaceId", ROOM),
    ),
];

/// #173 B7: `Free` commands that name a chat but carry nothing derived from its messages.
/// Each reason is why the command may run while that chat is locked and the session is closed.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const METADATA_ONLY: &[(&str, &str)] = &[
    (
        "friend_safety_words",
        "the friendship's comparison words from both identity keys; no message content is read.",
    ),
    (
        "set_friend_safety_verified",
        "marks the friendship verified; no message content is read or changed.",
    ),
    (
        "block_contact",
        "relationship state only; no message content is read or changed.",
    ),
    (
        "create_space_short_code",
        "link or code metadata only; no message content.",
    ),
    (
        "discard_dm_attachment_selection",
        "pending attachment-selection bookkeeping only; no chat message is read.",
    ),
    (
        "webxdc_instances",
        "Yapp names and counters only; no chat message is read.",
    ),
    (
        "my_yapp_sessions",
        "Yapp names and places only; no chat message is read, and a locked chat's sessions are left out.",
    ),
    (
        "my_yapps_add_file",
        "a Yapp bundle the person picked, kept in My Yapps; it names no chat and reads no message.",
    ),
    (
        "webxdc_bundle_setup",
        "reads only the picked bundle's setup-field declarations; it names no chat and reads no message.",
    ),
    (
        "expressions_store_sticker",
        "a sticker image the person picked or received; it names no chat and reads no message.",
    ),
    (
        "discard_space_attachment_selection",
        "pending attachment-selection bookkeeping only; no chat message is read.",
    ),
    (
        "ignore_contact",
        "relationship state only; no message content is read or changed.",
    ),
    (
        "remove_dm_attachment_selection_file",
        "pending attachment-selection bookkeeping only; no chat message is read.",
    ),
    (
        "remove_friend",
        "relationship state only; no message content is read or changed.",
    ),
    (
        "remove_ignored_request",
        "relationship state only; no message content is read or changed.",
    ),
    (
        "remove_space_attachment_selection_file",
        "pending attachment-selection bookkeeping only; no chat message is read.",
    ),
    (
        "report_delivery_status",
        "report receipt metadata only; no message text.",
    ),
    (
        "request_friend_from_space",
        "friend-request metadata only; no message content.",
    ),
    (
        "scoped_accept_ownership",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_add_space_sound",
        "Space sound pack metadata and clips only; no message content.",
    ),
    (
        "scoped_appoint_admin",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_approve_join_request",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_archive_category",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_assign_role",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_cancel_invite",
        "link or code metadata only; no message content.",
    ),
    (
        "scoped_cancel_pending_join",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_category_permissions",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_channel_access",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_channel_permissions",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_channel_typers",
        "presence, typing or voice metadata only; no message content.",
    ),
    (
        "scoped_check_outgoing_text",
        "word-filter settings and the caller's own draft only; no stored message.",
    ),
    (
        "scoped_choose_join_history",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_clear_space_avatar",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_clear_space_banner",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_clear_channel_cover",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_close_ownership_offer",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_create_category",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_create_channel",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_create_group_link",
        "link or code metadata only; no message content.",
    ),
    (
        "scoped_create_invite_link",
        "link or code metadata only; no message content.",
    ),
    (
        "scoped_create_join_link",
        "link or code metadata only; no message content.",
    ),
    (
        "scoped_define_role",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_delete_role",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_deny_join_request",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_fetch_space_avatar",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_fetch_space_banner",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_fetch_channel_cover",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_fetch_space_sound",
        "Space sound pack metadata and clips only; no message content.",
    ),
    (
        "scoped_grant_channel_access",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_history_policy",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_join_guard",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_recent_joins",
        "membership state only; no message content.",
    ),
    (
        "scoped_set_join_guard",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_space_onboarding",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_set_space_onboarding",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_accept_space_onboarding",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_join_link_text",
        "link or code metadata only; no message content.",
    ),
    (
        "scoped_join_links",
        "link or code metadata only; no message content.",
    ),
    (
        "scoped_join_policy",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_keep_own_channel_permissions",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_kick_member",
        "membership state only; no message content.",
    ),
    (
        "scoped_leave_space",
        "membership state only; no message content.",
    ),
    (
        "scoped_member_photo",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_bot_commands",
        "a member's slash commands: names, descriptions and options; no message content.",
    ),
    (
        "scoped_move_channel",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_move_channel_and_sync",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_offer_ownership",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_pending_join_requests",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_remove_admin",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_remove_space_sound",
        "Space sound pack metadata and clips only; no message content.",
    ),
    (
        "scoped_remove_syncing_space",
        "local sync state only; no message content.",
    ),
    (
        "scoped_rename_category",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_rename_space",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_replace_channel_access",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_request_member_cards",
        "Space metadata only; no message content.",
    ),
    (
        "scoped_retry_syncing_space",
        "local sync state only; no message content.",
    ),
    (
        "scoped_revoke_channel_access",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_revoke_join_link",
        "link or code metadata only; no message content.",
    ),
    (
        "scoped_search_space_members",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_send_pacing",
        "channel pacing settings only; no message content.",
    ),
    (
        "scoped_set_category_permission_override",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_set_channel_permission_override",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_set_history_policy",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_set_join_policy",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_set_new_member_wait",
        "channel pacing settings only; no message content.",
    ),
    (
        "scoped_set_on_screen",
        "the on-screen marker only; no message content.",
    ),
    (
        "scoped_set_slow_mode",
        "channel pacing settings only; no message content.",
    ),
    (
        "scoped_set_space_avatar",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_set_space_banner",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_set_channel_cover",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_set_space_relay_trust",
        "relay settings only; no message content.",
    ),
    (
        "scoped_set_space_relays",
        "relay settings only; no message content.",
    ),
    (
        "scoped_set_channel_chat",
        "Space and channel settings only; it names a text channel but reads no message content.",
    ),
    (
        "scoped_set_word_filter",
        "word-filter settings and the caller's own draft only; no stored message.",
    ),
    (
        "scoped_space_avatar_image",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_space_banner_image",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_channel_cover_image",
        "profile or Space image metadata only; no message content.",
    ),
    (
        "scoped_space_bans",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_space_channels",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_space_members_by_id",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_space_members_page",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_space_moderation",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_space_presence",
        "presence, typing or voice metadata only; no message content.",
    ),
    (
        "scoped_space_relay_status",
        "relay connection state only; no message content.",
    ),
    (
        "scoped_space_relays",
        "relay settings only; no message content.",
    ),
    (
        "scoped_space_roles",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_space_sounds",
        "Space sound pack metadata and clips only; no message content.",
    ),
    (
        "scoped_space_personal_sounds",
        "Space sound pack metadata and clips only; no message content.",
    ),
    (
        "scoped_set_space_personal_sounds",
        "Space sound pack metadata and clips only; no message content.",
    ),
    (
        "scoped_sync_channel_permissions",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_targeted_invites",
        "link or code metadata only; no message content.",
    ),
    (
        "scoped_unassign_role",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_unban_member",
        "membership state only; no message content.",
    ),
    (
        "scoped_update_channel",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_update_role",
        "Space settings, roles, access or membership metadata only; no message content.",
    ),
    (
        "scoped_update_space_sound",
        "Space sound pack metadata and clips only; no message content.",
    ),
    (
        "scoped_voice_participants",
        "presence, typing or voice metadata only; no message content.",
    ),
    (
        "scoped_void_loss",
        "membership and permission state only; no message content.",
    ),
    (
        "scoped_word_filter",
        "word-filter settings and the caller's own draft only; no stored message.",
    ),
    (
        "scoped_automod",
        "AutoMod settings only; no message content.",
    ),
    (
        "scoped_set_automod",
        "AutoMod settings only; no message content.",
    ),
    (
        "screen_share_answer_control",
        "the sharer's allow or decline of a control request; no message content.",
    ),
    (
        "screen_share_answer_draw",
        "the sharer's allow or decline of a draw request; no message content.",
    ),
    (
        "screen_share_control_prepare",
        "the captured monitor's bounds for control; no message content.",
    ),
    (
        "screen_share_overlay_draw",
        "drawing strokes over a live share; no message content.",
    ),
    (
        "screen_share_overlay_control",
        "the control glow's name and colour; no message content.",
    ),
    (
        "screen_share_overlay_hide",
        "closes the sharer's draw overlay; no message content.",
    ),
    (
        "screen_share_overlay_show",
        "opens the sharer's draw overlay for a live share; no message content.",
    ),
    (
        "screen_share_release_control",
        "gives remote control back; no message content.",
    ),
    (
        "screen_share_request_control",
        "a viewer's request to control a live share; no message content.",
    ),
    (
        "screen_share_request_draw",
        "a viewer's request to draw on a live share; no message content.",
    ),
    (
        "screen_share_revoke_control",
        "ends a viewer's control grant; no message content.",
    ),
    (
        "screen_share_revoke_draw",
        "ends a viewer's drawing grant; no message content.",
    ),
    (
        "screen_share_send_control_input",
        "pointer, key and text events for a live grant; no message content.",
    ),
    (
        "screen_share_stop_control",
        "stops remote control; no message content.",
    ),
    (
        "screen_share_send_stroke",
        "the caller's own drawing strokes on a live share; no message content.",
    ),
    (
        "screen_share_push_frames",
        "the raw body is the caller's own outgoing share frames; it names no chat.",
    ),
    (
        "save_sticker_pack",
        "the raw body is the pack maker's own zip and the header only its pack id; it names no \
         chat and reads no message.",
    ),
    (
        "sticker_pack_file_open",
        "the raw body is a pack zip the person picked; it names no chat and reads no message.",
    ),
    (
        "screen_share_report_media_error",
        "media error metadata only; no message content.",
    ),
    (
        "screen_share_streamers",
        "presence, typing or voice metadata only; no message content.",
    ),
    (
        "space_join_link_code",
        "link or code metadata only; no message content.",
    ),
    (
        "space_short_codes",
        "link or code metadata only; no message content.",
    ),
    (
        "unblock_contact",
        "relationship state only; no message content is read or changed.",
    ),
];

/// Commands whose handler runs and removes a locked chat's content itself.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const REDACTED: &[&str] = &[
    "storage_snapshot",
    "storage_delete",
    "storage_yapp_delete",
    "storage_unshare",
    "storage_prune",
    "dm_call_log",
    "dm_history_share_pending",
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
    "activity_catalog",
    "activity_status",
    "activity_status_stop",
    "activity_status_tick",
    // Ends every local bot's AI access, reading nothing.
    "ai_stop_everywhere",
    "get_activity_settings",
    "set_activity_settings",
    "cancel_delivery",
    "dm_call_accept",
    "dm_call_accept_permission",
    "dm_call_decline",
    "dm_call_hang_up",
    "dm_call_set_flags",
    "dm_call_speakers",
    "dm_call_state",
    "dm_cancel_attachment_fetch",
    "dm_cancel_attachment_wait",
    "pending_sends_discard",
    "pending_sends_list",
    "pending_sends_mark",
    "pending_sends_put",
    "scoped_cancel_attachment_fetch",
    "scoped_cancel_attachment_wait",
    "scoped_decline_group_call",
    "scoped_group_call_attention",
    "scoped_voice_leave",
    "scoped_voice_set_flags",
    "scoped_voice_set_peer_volume",
    "scoped_voice_set_push_to_talk",
    "scoped_voice_set_transmit",
    "scoped_voice_speakers",
    "scoped_voice_try_another_route",
];

/// Commands refused whenever a chat is locked and the Locked chats session is closed: a local
/// bot's script runs with the user's rights and could read a locked chat, so it is not managed
/// (created, started, given code, paired) while one is locked.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const REFUSED_WHILE_CHATS_LOCKED: &[&str] = &[
    "bot_add_request",
    "local_bot_create",
    "local_bot_list",
    "local_bot_control",
    "local_bot_script_pick",
    "local_bot_install",
    "local_bot_owner_approve",
    "local_bot_pair_code",
    "local_bot_delete",
    "local_bot_mcp_status",
    "local_bot_mcp_enable",
    "local_bot_mcp_rotate",
    "local_bot_mcp_disable",
    "local_bot_mcp_set",
    "local_bot_mcp_folder_pick",
    "local_bot_mcp_directory",
    "local_bot_mcp_decide",
    "local_bot_mcp_audit",
];

/// Whether `command` is refused now, `chats_locked` saying a chat is locked and the session
/// closed.
pub(crate) fn refused_while_chats_locked(command: &str, chats_locked: bool) -> bool {
    chats_locked && REFUSED_WHILE_CHATS_LOCKED.contains(&command)
}

/// Every other registered command: it names no chat target.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const FREE: &[&str] = &[
    "media_access_request",
    "bot_add_preview",
    "bot_owner_confirm",
    "bot_owner_issue_code",
    "bot_owner_enter_code",
    "bot_owner_bots",
    "bot_owner_control",
    "bot_owner_unpair",
    "abandon_account_restore",
    "accept_contact",
    "account_backup_status",
    "accounts_add",
    "accounts_avatar",
    "accounts_bind_ui",
    "accounts_list",
    "accounts_remove",
    "accounts_rename",
    "accounts_report_unread",
    "accounts_set_auto_open",
    "accounts_set_while_inactive",
    "accounts_switch",
    "acknowledge_startup_store_notice",
    "answer_pairing_words",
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
    "cancel_pairing_approval",
    "cancel_pairing_code",
    "cancel_update",
    "chat_lock_close",
    "chat_lock_open",
    "chat_lock_open_with_code",
    "chat_lock_reset_code",
    "chat_lock_set",
    "chat_lock_set_code",
    "chat_lock_set_entry_hidden",
    "chat_lock_status",
    "chat_lock_touch",
    "check_mailbox_change",
    "clear_content_cache",
    "clear_system_notifications",
    "clipboard_read_text",
    "community_catalog",
    "community_check_mailbox",
    "community_check_relay",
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
    "decide_restore_answered_friends",
    "decline_friend_backup",
    "delete_device_messages",
    "delete_old_data",
    "diagnostics_archive",
    "discard_dm_attachment_selection",
    "discard_space_attachment_selection",
    "download_update",
    "enable_device_admin",
    "export_account_backup",
    "export_data_folder",
    "export_logs",
    "expressions_delete",
    "expressions_sticker_bytes",
    "expressions_store_sticker",
    "finish_account_backup_import",
    "friend_request_sources",
    "friend_short_code",
    "get_account_sync_diagnostic",
    "get_app_health",
    "get_app_snapshot",
    "get_connected_peers",
    "get_content_resource_settings",
    "answer_yapp_storage_quota",
    "get_desktop_build_provenance",
    "get_dm_history_sync_status",
    "get_network_diagnostic",
    "get_presence_settings",
    "get_receipt_settings",
    "get_start_with_windows",
    "get_startup_phase",
    "get_startup_store_notice",
    "gif_provider_key_clear",
    "gif_provider_key_presence",
    "gif_provider_key_set",
    "gif_provider_key_test",
    "gif_provider_page",
    "ignore_contact",
    "import_account",
    "import_account_backup",
    "install_update",
    "join_space_by_code",
    "keep_unused_device",
    "link_previews_get",
    "link_previews_set",
    "link_video_public_host",
    "link_video_wrapper_available",
    "list_old_data",
    "local_device_default_name",
    "lock_indicators",
    "lock_settings_status",
    "log_notification_gate",
    "mailbox_settings",
    "merge_friend_backup",
    "message_clock_notice",
    "mobile_audio_set_speaker",
    "mobile_audio_state",
    "move_data_aside_and_restart",
    "note_restore_attempt",
    "permanent_friend_code",
    "persist_backup_preferences",
    "prepare_friend_invite",
    "preview_content_resource_settings",
    "profile_avatar",
    "push_settings_get",
    "push_settings_set",
    "read_server_link",
    "recover_data_and_restart",
    "recovery_clipboard_copy",
    "recovery_words_available",
    "recovery_words_capture",
    "relay_settings",
    "remove_devices",
    "remove_dm_attachment_selection_file",
    "remove_friend",
    "remove_ignored_request",
    "remove_space_attachment_selection_file",
    "rename_local_device",
    "report_delivery_status",
    "request_friend",
    "request_friend_by_code",
    "request_friend_from_space",
    "request_storage_compaction",
    "reset_revoked_device",
    "resolve_restore_account_backup_selection",
    "resolve_short_code",
    "restore_backup_available",
    "restore_answered_friends",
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
    "rotate_space_short_code",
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
    "scoped_add_space_sound",
    "scoped_appoint_admin",
    "scoped_approve_join_request",
    "scoped_archive_category",
    "scoped_assign_role",
    "scoped_cancel_invite",
    "scoped_cancel_pending_join",
    "scoped_category_permissions",
    "scoped_channel_access",
    "scoped_channel_permissions",
    "scoped_channel_typers",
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
    "scoped_delete_role",
    "scoped_deny_join_request",
    "scoped_fetch_space_avatar",
    "scoped_fetch_space_banner",
    "scoped_fetch_channel_cover",
    "scoped_fetch_space_sound",
    "scoped_grant_channel_access",
    "scoped_history_policy",
    "scoped_join_guard",
    "scoped_recent_joins",
    "scoped_set_join_guard",
    "scoped_space_onboarding",
    "scoped_set_space_onboarding",
    "scoped_accept_space_onboarding",
    "scoped_join_link_text",
    "scoped_join_links",
    "scoped_join_policy",
    "scoped_join_request_counts",
    "scoped_keep_own_channel_permissions",
    "scoped_kick_member",
    "scoped_leave_space",
    "scoped_list_spaces",
    "scoped_member_photo",
    "scoped_bot_commands",
    "scoped_mirror_spaces",
    "scoped_move_channel",
    "scoped_move_channel_and_sync",
    "scoped_offer_ownership",
    "scoped_pending_join_requests",
    "scoped_pending_joins",
    "scoped_preview_join",
    "scoped_redeem_invite_link",
    "scoped_redeem_join_link",
    "scoped_remove_admin",
    "scoped_remove_space_sound",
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
    "scoped_set_space_wake_waker",
    "scoped_space_wake_wakers",
    "scoped_set_new_member_wait",
    "scoped_set_on_screen",
    "scoped_set_slow_mode",
    "scoped_set_space_avatar",
    "scoped_set_space_banner",
    "scoped_set_channel_cover",
    "scoped_set_space_relay_trust",
    "scoped_set_space_relays",
    "scoped_set_channel_chat",
    "scoped_set_word_filter",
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
    "scoped_space_relay_status",
    "scoped_space_relays",
    "scoped_space_roles",
    "scoped_space_sounds",
    "scoped_space_personal_sounds",
    "scoped_set_space_personal_sounds",
    "scoped_spaces_dashboard",
    "scoped_sync_channel_permissions",
    "scoped_targeted_invites",
    "scoped_unassign_role",
    "scoped_unban_member",
    "scoped_update_channel",
    "scoped_update_role",
    "scoped_update_session_priorities",
    "scoped_update_space_sound",
    "scoped_voice_devices",
    "scoped_voice_mic_test",
    "scoped_voice_participants",
    "scoped_voice_peer_volumes",
    "scoped_voice_select_devices",
    "scoped_voice_set_input_sensitivity",
    "scoped_voice_set_noise_suppression",
    "scoped_voice_set_system_echo",
    "scoped_voice_state",
    "scoped_void_loss",
    "scoped_word_filter",
    "scoped_automod",
    "scoped_set_automod",
    "screen_share_ack_frames",
    "screen_share_answer_control",
    "screen_share_answer_draw",
    "screen_share_arm_capture",
    "screen_share_cancel_pick_native",
    "screen_share_change_source_native",
    "screen_share_control_prepare",
    "screen_share_disarm_capture",
    "screen_share_native_preview",
    "screen_share_native_sources",
    "screen_share_open_capture_settings",
    "screen_share_overlay_control",
    "screen_share_overlay_draw",
    "screen_share_overlay_hide",
    "screen_share_overlay_show",
    "screen_share_push_frames",
    "screen_share_release_control",
    "screen_share_report_media_error",
    "screen_share_request_control",
    "screen_share_request_draw",
    "screen_share_request_keyframe",
    "screen_share_revoke_control",
    "screen_share_send_control_input",
    "screen_share_stop_control",
    "screen_share_revoke_draw",
    "screen_share_send_stroke",
    "screen_share_set_help_relay",
    "screen_share_set_native_capture",
    "screen_share_set_stream_volume",
    "screen_share_settings",
    "screen_share_start",
    "screen_share_start_native",
    "screen_share_state",
    "screen_share_stop",
    "screen_share_streamers",
    "screen_share_unsubscribe",
    "screen_share_unsubscribe_all",
    "screen_share_update",
    "screen_share_update_native",
    "screen_share_open_frames",
    "screen_share_subscribe",
    "screen_share_set_subscription",
    "screen_share_subscription_status",
    "screen_share_report_stats",
    "set_account_notice_language",
    "set_account_notice_policy",
    "set_app_icon",
    "set_background_notify_policy",
    "set_dm_photo_downloads",
    "set_backup_buddies",
    "set_backup_friends_enabled",
    "set_friend_request_sources",
    "set_lock_calls_require_unlock",
    "set_mailbox_settings",
    "set_main_window_background",
    "set_presence_settings",
    "set_receipt_settings",
    "set_relay_settings",
    "set_start_with_windows",
    "set_tray_locale",
    "quit_app",
    "show_pairing_code",
    "skip_restore_backup_search",
    "add_personal_sound",
    "fetch_personal_sound",
    "personal_sounds",
    "remove_personal_sound",
    "update_personal_sound",
    "soundboard_default_pack",
    "soundboard_favourites",
    "soundboard_play",
    "soundboard_preview",
    "soundboard_preview_source",
    "soundboard_set_favourites",
    "soundboard_set_settings",
    "soundboard_settings",
    "soundboard_stop_preview",
    "space_join_link_code",
    "space_short_codes",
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
    "summon_main_window",
    "sync_status",
    "test_mailbox",
    "test_relay",
    "unblock_contact",
    "update_configuration",
    "update_content_resource_settings",
    "set_poke_receive",
    "dm_poke_settings",
    "update_profile",
    "use_default_server",
    "voice_devices_changed",
    "web_storage_purge_ack",
    "web_storage_purge_pending",
    "my_yapps_add_catalog",
    "my_yapps_add_file",
    "my_yapps_bundle",
    "webxdc_bundle_setup",
    "my_yapps_link_add",
    "my_yapps_link_preview",
    "my_yapps_list",
    "my_yapps_remove",
    // Names an instance: the handler refuses its chat while it is locked (`chat_lock_blocks`).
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
    "yapp_reminders_ack",
    "webxdc_set_theme",
    "webxdc_import_answer",
    "webxdc_catalog_fetch",
    "webxdc_close",
    "webxdc_e2e_deliver_update",
    "webxdc_e2e_native_windows",
    "webxdc_e2e_forget_instance",
    "webxdc_e2e_open_hostile",
    "webxdc_e2e_probe_snapshot",
    "webxdc_e2e_probe_proxy",
    "webxdc_e2e_updates",
    "webxdc_e2e_write_report",
    "webxdc_compact_room",
    "webxdc_open",
    "webxdc_video_event",
    "webxdc_platform_status",
    "webxdc_remove_instance",
    "webxdc_set_bounds",
    "webxdc_set_visible",
    "webxdc_status",
    "webxdc_instances",
    "my_yapp_sessions",
];

/// The guard's whole decision for one command, so a test can run a command through it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Refused,
    Pass,
}

/// Whether `command` with `payload` and request `headers` may run now.
pub(crate) fn before_command(
    state: &DesktopState,
    command: &str,
    payload: &InvokeBody,
    headers: &HeaderMap,
) -> Decision {
    if let Some(spec) = TARGETS
        .iter()
        .find(|(name, _)| *name == command)
        .map(|(_, spec)| spec)
        && refuses(state, spec, payload, headers)
    {
        return Decision::Refused;
    }
    if REFUSED_WHILE_CHATS_LOCKED.contains(&command)
        && refused_while_chats_locked(command, !state.chat_lock_blocked_targets().is_empty())
    {
        return Decision::Refused;
    }
    Decision::Pass
}

/// `handler` behind the chat-lock guard.
pub(crate) fn guarded<R: Runtime>(
    handler: impl Fn(Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        let webview = invoke.message.webview();
        let Some(state) = crate::account_host::current(webview.app_handle()) else {
            return handler(invoke);
        };
        if before_command(
            &state,
            invoke.message.command(),
            invoke.message.payload(),
            invoke.message.headers(),
        ) == Decision::Refused
        {
            invoke
                .resolver
                .reject(CommandError::from_code("chat_locked"));
            return true;
        }
        handler(invoke)
    }
}

/// Whether `spec`'s target is locked and the session is closed: the guard's one question.
pub(crate) fn refuses(
    state: &DesktopState,
    spec: &TargetSpec,
    payload: &InvokeBody,
    headers: &HeaderMap,
) -> bool {
    match spec {
        TargetSpec::BinaryNested(object, key, kind) => {
            match binary_target(payload, object, key, *kind) {
                Some(target) => state.chat_lock_blocks(target),
                // The handler refuses the same malformed metadata; fail closed in the guard too.
                None => true,
            }
        }
        _ => target_from_request(spec, payload, headers)
            .is_some_and(|target| state.chat_lock_blocks(target)),
    }
}

/// The target a binary command's handler will deserialize: an object metadata value whose
/// `object` field is an object holding `key`. Arrays, scalars and missing fields resolve nothing.
fn binary_target(
    payload: &InvokeBody,
    object: &str,
    key: &str,
    kind: ChatLockKind,
) -> Option<ChatLockTarget> {
    let meta = crate::ipc_binary::envelope_meta(payload)?;
    let meta = meta.as_object()?;
    let request = meta.get(object)?.as_object()?;
    target_from_value(request.get(key)?, kind)
}

fn target_from_request(
    spec: &TargetSpec,
    payload: &InvokeBody,
    headers: &HeaderMap,
) -> Option<ChatLockTarget> {
    match spec {
        TargetSpec::PasteHeader => paste_target(payload, headers),
        TargetSpec::BinaryNested(object, key, kind) => binary_target(payload, object, key, *kind),
        _ => match payload {
            InvokeBody::Json(_) => target_from_payload(spec, payload),
            InvokeBody::Raw(_) => {
                let meta = crate::ipc_binary::envelope_meta(payload)?;
                target_from_payload(spec, &InvokeBody::Json(meta))
            }
        },
    }
}

/// A paste names its tray inside its piece header, the body being the file's raw bytes.
fn paste_target(payload: &InvokeBody, headers: &HeaderMap) -> Option<ChatLockTarget> {
    let header = crate::composer_attachment_commands::paste_header(headers, payload);
    let piece = crate::state::pasted_header(header).ok()?;
    match piece.target() {
        crate::state::PastedTarget::Dm { peer_account_id } => target_from_hex(peer_account_id, DM),
        crate::state::PastedTarget::Space { space_id, .. } => target_from_hex(space_id, ROOM),
    }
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
        TargetSpec::Nested(object, key, kind) => payload
            .get(*object)?
            .get(*key)
            .and_then(|value| target_from_value(value, *kind)),
        TargetSpec::BinaryNested(object, key, kind) => payload
            .get(*object)?
            .get(*key)
            .and_then(|value| target_from_value(value, *kind)),
        TargetSpec::Download(key) => payload.get(*key).and_then(download_target),
        TargetSpec::PasteHeader => None,
    }
}

/// A download's target names its chat as the first raw id of its one `dm` or `space` list.
fn download_target(value: &Value) -> Option<ChatLockTarget> {
    let mut entries = value.as_object()?.iter();
    let (kind, ids) = entries.next()?;
    if entries.next().is_some() {
        return None;
    }
    let id = raw_id(ids.as_array()?.first()?)?;
    match kind.as_str() {
        "dm" => Some(ChatLockTarget::dm(hub_core::ids::AccountId::from_bytes(id))),
        "space" => Some(ChatLockTarget::room(hub_core::ids::RoomId::from_bytes(id))),
        _ => None,
    }
}

fn raw_id(value: &Value) -> Option<[u8; 32]> {
    let bytes = value.as_array()?;
    if bytes.len() != 32 {
        return None;
    }
    let mut id = [0_u8; 32];
    for (slot, byte) in id.iter_mut().zip(bytes) {
        *slot = u8::try_from(byte.as_u64()?).ok()?;
    }
    Some(id)
}

fn target_from_value(value: &Value, kind: ChatLockKind) -> Option<ChatLockTarget> {
    target_from_hex(value.as_str()?, kind)
}

fn target_from_hex(id: &str, kind: ChatLockKind) -> Option<ChatLockTarget> {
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

    /// M2: managing a local bot, or adding any bot to a chat, is refused while
    /// a chat is locked, allowed otherwise.
    #[test]
    fn local_bot_commands_are_refused_while_a_chat_is_locked() {
        for command in REFUSED_WHILE_CHATS_LOCKED {
            assert!(
                command.starts_with("local_bot_") || *command == "bot_add_request",
                "{command}"
            );
            assert!(refused_while_chats_locked(command, true));
            assert!(!refused_while_chats_locked(command, false));
        }
        assert!(!FREE.iter().any(|command| command.starts_with("local_bot_")));
        assert!(!refused_while_chats_locked("bot_owner_bots", true));
    }

    #[test]
    fn every_registered_command_is_classified_exactly_once() {
        let registered = registered();
        assert!(registered.len() > 300, "the parse found the list");
        let targets: BTreeSet<_> = TARGETS.iter().map(|(name, _)| (*name).to_owned()).collect();
        let redacted: BTreeSet<_> = REDACTED.iter().map(|name| (*name).to_owned()).collect();
        let passive: BTreeSet<_> = PASSIVE.iter().map(|name| (*name).to_owned()).collect();
        let free: BTreeSet<_> = FREE.iter().map(|name| (*name).to_owned()).collect();
        let locked: BTreeSet<_> = REFUSED_WHILE_CHATS_LOCKED
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        for (class, list) in [
            ("targets", TARGETS.len()),
            ("redacted", REDACTED.len()),
            ("passive", PASSIVE.len()),
            ("free", FREE.len()),
            (
                "refused while chats are locked",
                REFUSED_WHILE_CHATS_LOCKED.len(),
            ),
        ] {
            let set = match class {
                "targets" => targets.len(),
                "redacted" => redacted.len(),
                "passive" => passive.len(),
                "free" => free.len(),
                _ => locked.len(),
            };
            assert_eq!(set, list, "a {class} name repeats");
        }
        let classes = [&targets, &redacted, &passive, &free, &locked];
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

    /// Every `#[tauri::command]`'s argument names, read from the crate's sources.
    fn command_signatures() -> std::collections::BTreeMap<String, BTreeSet<String>> {
        use std::path::Path;

        fn visit(directory: &Path, files: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
            for entry in std::fs::read_dir(directory)? {
                let path = entry?.path();
                if path.is_dir() {
                    visit(&path, files)?;
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    files.push(path);
                }
            }
            Ok(())
        }

        fn arguments(source: &str) -> Vec<String> {
            let mut names = Vec::new();
            let mut depth = 0_usize;
            let mut start = 0_usize;
            let mut push = |part: &str| {
                if let Some(colon) = part.find(':')
                    && let Some(name) = part[..colon].split_whitespace().last()
                {
                    names.push(name.to_owned());
                }
            };
            for (index, character) in source.char_indices() {
                match character {
                    '(' | '<' | '[' => depth += 1,
                    ')' | '>' | ']' => depth = depth.saturating_sub(1),
                    ',' if depth == 0 => {
                        push(&source[start..index]);
                        start = index + 1;
                    }
                    _ => {}
                }
            }
            push(&source[start..]);
            names
        }

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        visit(&root, &mut files).expect("the command sources are readable");
        let mut signatures = std::collections::BTreeMap::new();
        for file in files {
            let source = std::fs::read_to_string(&file).expect("a command source is readable");
            let mut rest = source.as_str();
            while let Some(marker) = rest.find("#[tauri::command]") {
                let after = &rest[marker..];
                let Some(function) = after.find("fn ") else {
                    break;
                };
                let signature = &after[function + "fn ".len()..];
                let name: String = signature
                    .chars()
                    .take_while(|character| character.is_alphanumeric() || *character == '_')
                    .collect();
                let Some(open) = signature.find('(') else {
                    break;
                };
                let mut depth = 0_usize;
                let mut close = None;
                for (index, character) in signature[open..].char_indices() {
                    match character {
                        '(' => depth += 1,
                        ')' => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                close = Some(open + index);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                let Some(close) = close else { break };
                signatures.insert(
                    name,
                    arguments(&signature[open + 1..close]).into_iter().collect(),
                );
                rest = &after[function + "fn ".len()..];
            }
        }
        signatures
    }

    /// #173 B7: a free command that names a chat must be listed with its reason.
    #[test]
    fn free_commands_that_name_a_chat_are_metadata_only() {
        let signatures = command_signatures();
        assert!(signatures.len() > 300, "the parse found the commands");
        let chat: BTreeSet<&str> = [
            "peerAccountId",
            "peer_account_id",
            "spaceId",
            "space_id",
            "groupId",
            "group_id",
            "target",
        ]
        .into_iter()
        .collect();
        let metadata: BTreeSet<&str> = METADATA_ONLY.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            metadata.len(),
            METADATA_ONLY.len(),
            "a metadata name repeats"
        );
        for name in FREE {
            let Some(arguments) = signatures.get(*name) else {
                continue;
            };
            if arguments
                .iter()
                .any(|argument| chat.contains(argument.as_str()))
            {
                assert!(
                    metadata.contains(name),
                    "{name} names a chat and is not in METADATA_ONLY"
                );
            }
        }
        for (name, reason) in METADATA_ONLY {
            assert!(FREE.contains(name), "{name} is not a free command");
            assert!(!reason.trim().is_empty(), "{name} needs a reason");
        }
        // A command that takes the raw `Request` reads headers and a body no argument name
        // shows (desktop-host-2 M1: the paste names its chat in a header).
        let targets: BTreeSet<&str> = TARGETS.iter().map(|(name, _)| *name).collect();
        let raw = raw_request_commands();
        assert!(
            raw.contains("stage_pasted_attachment"),
            "the parse found the raw-request commands: {raw:?}"
        );
        for name in &raw {
            assert!(
                targets.contains(name.as_str()) || metadata.contains(name.as_str()),
                "{name} takes the raw request: put it in TARGETS or in METADATA_ONLY with a reason"
            );
        }
    }

    /// The commands whose signature takes Tauri's raw `Request<'_>`, read from the sources.
    fn raw_request_commands() -> BTreeSet<String> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut pending = vec![root];
        let mut names = BTreeSet::new();
        while let Some(directory) = pending.pop() {
            for entry in std::fs::read_dir(&directory).expect("the command sources are readable") {
                let path = entry.expect("a source entry is readable").path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                // This file names the marker in its own tests.
                if path.extension().is_none_or(|extension| extension != "rs")
                    || path
                        .file_name()
                        .is_some_and(|name| name == "chat_lock_guard.rs")
                {
                    continue;
                }
                let source = std::fs::read_to_string(&path).expect("a source is readable");
                for (marker, _) in source.match_indices("#[tauri::command") {
                    let after = &source[marker..];
                    let Some(function) = after.find("fn ") else {
                        continue;
                    };
                    let signature = &after[function + "fn ".len()..];
                    let end = signature.find('{').unwrap_or(signature.len());
                    if signature[..end].contains("Request<'_>") {
                        names.insert(
                            signature
                                .chars()
                                .take_while(|character| {
                                    character.is_alphanumeric() || *character == '_'
                                })
                                .collect(),
                        );
                    }
                }
            }
        }
        names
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
            TargetSpec::Nested(object, key, ChatLockKind::Dm) => {
                serde_json::json!({ *object: { *key: dm } })
            }
            TargetSpec::Nested(object, key, ChatLockKind::Room) => {
                serde_json::json!({ *object: { *key: room } })
            }
            TargetSpec::BinaryNested(object, key, ChatLockKind::Dm) => {
                serde_json::json!({ *object: { *key: dm } })
            }
            TargetSpec::BinaryNested(object, key, ChatLockKind::Room) => {
                serde_json::json!({ *object: { *key: room } })
            }
            TargetSpec::Download(key) => {
                let id = data_encoding::HEXLOWER.decode(dm.as_bytes()).unwrap();
                let id: Vec<serde_json::Value> = id.iter().map(|byte| (*byte).into()).collect();
                serde_json::json!({ *key: { "dm": [id] } })
            }
            // Android's shape: the piece header and the bytes both travel in the JSON body.
            TargetSpec::PasteHeader => serde_json::json!({
                "header": paste_header_for(serde_json::json!({ "kind": "dm", "peerAccountId": dm })),
                "piece": data_encoding::BASE64.encode(b"abc"),
            }),
        };
        InvokeBody::Json(body)
    }

    /// The base64 piece header the page sends with the first (and here only) piece of a paste.
    fn paste_header_for(target: serde_json::Value) -> String {
        let piece = serde_json::json!({
            "target": target,
            "base": null,
            "fileName": "note.txt",
            "size": 3,
            "upload": null,
        });
        data_encoding::BASE64.encode(piece.to_string().as_bytes())
    }

    /// Opus desktop-host-2 M1: a paste names its tray only inside its piece header. A paste to a
    /// locked DM or Space is refused in both shapes the page sends (desktop: raw bytes plus the
    /// `x-yappers-paste` header; Android: one JSON body); a paste to an unlocked DM passes the
    /// guard and stages.
    #[tokio::test]
    async fn a_paste_to_a_locked_chat_is_refused_and_an_unlocked_one_stages() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let locked_dm = crate::state::encode_id(&[7; 32]);
        let locked_room = crate::state::encode_id(&[8; 32]);
        let open_dm = crate::state::encode_id(&[9; 32]);
        state.chat_lock_set_session_for_test(true);
        for target in [format!("dm:{locked_dm}"), format!("group:{locked_room}")] {
            state
                .chat_lock_set(
                    &target,
                    true,
                    crate::state::ChatLockGate {
                        password: None,
                        use_password: true,
                        reason: String::new(),
                    },
                )
                .await
                .unwrap();
        }
        state.chat_lock_set_session_for_test(false);

        let dm = |peer: &str| serde_json::json!({ "kind": "dm", "peerAccountId": peer });
        let desktop = |target: serde_json::Value| {
            let mut headers = HeaderMap::new();
            headers.insert(
                crate::state::PASTED_HEADER,
                paste_header_for(target).parse().unwrap(),
            );
            (InvokeBody::Raw(b"abc".to_vec()), headers)
        };
        let android = |target: serde_json::Value| {
            (
                InvokeBody::Json(serde_json::json!({
                    "header": paste_header_for(target),
                    "piece": data_encoding::BASE64.encode(b"abc"),
                })),
                HeaderMap::new(),
            )
        };
        let space = serde_json::json!({
            "kind": "space",
            "spaceId": locked_room,
            "channelId": crate::state::encode_id(&[10; 32]),
        });
        for (body, headers) in [
            desktop(dm(&locked_dm)),
            android(dm(&locked_dm)),
            desktop(space.clone()),
            android(space),
        ] {
            assert_eq!(
                before_command(&state, "stage_pasted_attachment", &body, &headers),
                Decision::Refused,
                "a paste into a locked chat's tray must be refused"
            );
        }

        for (body, headers) in [desktop(dm(&open_dm)), android(dm(&open_dm))] {
            assert_eq!(
                before_command(&state, "stage_pasted_attachment", &body, &headers),
                Decision::Pass,
                "a paste into an unlocked DM must pass the guard"
            );
            let header = crate::composer_attachment_commands::paste_header(&headers, &body);
            let piece = crate::state::pasted_header(header).unwrap();
            assert!(
                matches!(
                    state.stage_pasted(piece, b"abc").unwrap(),
                    crate::state::PasteProgress::Done { .. }
                ),
                "the unlocked DM's paste must stage"
            );
        }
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
            assert!(
                refuses(&state, spec, &body, &HeaderMap::new()),
                "{name} must be refused"
            );
        }
        // A typed target names its kind, so the same direct payload also refuses.
        assert!(refuses(
            &state,
            &TargetSpec::Typed("target"),
            &payload_for(&TargetSpec::Typed("target"), &dm_hex, &room_hex),
            &HeaderMap::new()
        ));
        state.chat_lock_set_session_for_test(true);
        for (name, spec) in TARGETS {
            let body = payload_for(spec, &dm_hex, &room_hex);
            assert!(
                !refuses(&state, spec, &body, &HeaderMap::new()),
                "{name} must run while open"
            );
        }
    }

    /// The command takes its peer inside `request`, so the guard must read the real invoke
    /// body rather than a payload built from the target spec.
    #[tokio::test]
    async fn webxdc_send_instance_is_refused_from_its_real_invoke_body() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state.chat_lock_set_session_for_test(true);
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
        state.chat_lock_set_session_for_test(false);
        let spec = TARGETS
            .iter()
            .find_map(|(name, spec)| (*name == "webxdc_send_instance").then_some(spec))
            .expect("webxdc_send_instance is a target command");
        let body = InvokeBody::Raw(crate::ipc_binary::encode_envelope(
            &serde_json::json!({
                "request": {
                    "peerAccountId": crate::state::encode_id(&[7; 32]),
                    "fileName": "app.xdc"
                }
            }),
            &[1, 2, 3],
        ));
        assert!(
            refuses(&state, spec, &body, &HeaderMap::new()),
            "a locked DM must refuse webxdc_send_instance's real invoke body"
        );
    }

    /// Webxdc S5: a locked Space or group refuses its channel apps' commands from their
    /// real invoke bodies.
    #[tokio::test]
    async fn the_channel_mini_app_commands_are_refused_for_a_locked_space() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state.chat_lock_set_session_for_test(true);
        let room = crate::state::encode_id(&[9; 32]);
        state
            .chat_lock_set(
                &format!("group:{room}"),
                true,
                crate::state::ChatLockGate {
                    password: None,
                    use_password: true,
                    reason: String::new(),
                },
            )
            .await
            .unwrap();
        state.chat_lock_set_session_for_test(false);
        let channel = crate::state::encode_id(&[10; 32]);
        for (command, request, binary) in [
            (
                "webxdc_send_channel_instance",
                serde_json::json!({
                    "roomId": room, "channelId": channel, "fileName": "app.xdc"
                }),
                true,
            ),
            (
                "webxdc_channel_instance",
                serde_json::json!({
                    "roomId": room, "channelId": channel,
                    "operationId": crate::state::encode_id(&[11; 32])
                }),
                false,
            ),
            (
                "webxdc_app_room",
                serde_json::json!({ "roomId": room, "channelId": channel }),
                false,
            ),
            (
                "webxdc_set_channel_app",
                serde_json::json!({
                    "roomId": room, "channelId": channel, "fileName": "app.xdc",
                    "resetState": false
                }),
                true,
            ),
        ] {
            let spec = TARGETS
                .iter()
                .find_map(|(name, spec)| (*name == command).then_some(spec))
                .expect("a channel mini app command is a target command");
            let meta = serde_json::json!({ "request": request });
            let body = if binary {
                InvokeBody::Raw(crate::ipc_binary::encode_envelope(&meta, &[1]))
            } else {
                InvokeBody::Json(meta)
            };
            assert!(
                refuses(&state, spec, &body, &HeaderMap::new()),
                "a locked Space must refuse {command}'s real invoke body"
            );
        }
    }

    /// The binary handlers' metadata must be objects with an object `request`; the guard fails
    /// closed on malformed metadata and follows locked/unlocked targets through both transports.
    #[tokio::test]
    async fn binary_handlers_refuse_malformed_metadata_and_resolve_both_transports() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let locked_dm = crate::state::encode_id(&[7; 32]);
        let open_dm = crate::state::encode_id(&[9; 32]);
        let locked_room = crate::state::encode_id(&[8; 32]);
        let open_room = crate::state::encode_id(&[10; 32]);
        state.chat_lock_set_session_for_test(true);
        for target in [format!("dm:{locked_dm}"), format!("group:{locked_room}")] {
            state
                .chat_lock_set(
                    &target,
                    true,
                    crate::state::ChatLockGate {
                        password: None,
                        use_password: true,
                        reason: String::new(),
                    },
                )
                .await
                .unwrap();
        }
        state.chat_lock_set_session_for_test(false);
        let spec = |command: &str| {
            TARGETS
                .iter()
                .find_map(|(name, spec)| (*name == command).then_some(spec))
                .expect("a binary target command")
        };
        let dm = spec("webxdc_send_instance");
        let room = spec("webxdc_send_channel_instance");
        let room_app = spec("webxdc_set_channel_app");
        let body = |meta: serde_json::Value, binary: bool| {
            if binary {
                InvokeBody::Raw(crate::ipc_binary::encode_envelope(&meta, &[1]))
            } else {
                InvokeBody::Json(meta)
            }
        };
        for binary in [true, false] {
            assert!(refuses(
                &state,
                dm,
                &body(
                    serde_json::json!({
                        "request": { "peerAccountId": locked_dm, "fileName": "a.xdc" }
                    }),
                    binary
                ),
                &HeaderMap::new()
            ));
            assert!(!refuses(
                &state,
                dm,
                &body(
                    serde_json::json!({
                        "request": { "peerAccountId": open_dm, "fileName": "a.xdc" }
                    }),
                    binary
                ),
                &HeaderMap::new()
            ));
            for spec in [room, room_app] {
                assert!(refuses(
                    &state,
                    spec,
                    &body(
                        serde_json::json!({
                            "request": { "roomId": locked_room, "channelId": open_room, "fileName": "a.xdc", "resetState": false }
                        }),
                        binary
                    ),
                    &HeaderMap::new()
                ));
                assert!(!refuses(
                    &state,
                    spec,
                    &body(
                        serde_json::json!({
                            "request": { "roomId": open_room, "channelId": locked_room, "fileName": "a.xdc", "resetState": false }
                        }),
                        binary
                    ),
                    &HeaderMap::new()
                ));
            }
        }
        for malformed in [
            serde_json::json!([{ "peerAccountId": open_dm, "fileName": "a.xdc" }]),
            serde_json::json!({ "request": [open_dm, "a.xdc"] }),
            serde_json::json!({ "request": "a.xdc" }),
            serde_json::json!({}),
        ] {
            for binary in [true, false] {
                assert!(
                    refuses(
                        &state,
                        dm,
                        &body(malformed.clone(), binary),
                        &HeaderMap::new()
                    ),
                    "malformed metadata must be refused before any handler"
                );
            }
        }
        // A raw envelope whose header itself is not an object is refused too.
        let raw_array = {
            let mut out = 2_u32.to_be_bytes().to_vec();
            out.extend_from_slice(b"[]");
            out
        };
        assert!(refuses(
            &state,
            dm,
            &InvokeBody::Raw(raw_array),
            &HeaderMap::new()
        ));
    }

    #[test]
    fn binary_envelopes_name_their_chat_for_the_guard() {
        let dm = crate::state::encode_id(&[7; 32]);
        let spec = TargetSpec::Nested("request", "peerAccountId", DM);
        let envelope = InvokeBody::Raw(crate::ipc_binary::encode_envelope(
            &serde_json::json!({ "request": { "peerAccountId": dm, "fileName": "app.xdc" } }),
            &[1, 2, 3],
        ));
        let target = target_from_request(&spec, &envelope, &HeaderMap::new())
            .expect("the envelope names its DM");
        assert_eq!(target.kind(), ChatLockKind::Dm);
        let mobile = InvokeBody::Json(serde_json::json!({
            "request": { "peerAccountId": dm, "fileName": "app.xdc" },
            "data": "AQID"
        }));
        assert_eq!(
            target_from_request(&spec, &mobile, &HeaderMap::new())
                .expect("the mobile fallback names its DM")
                .kind(),
            ChatLockKind::Dm
        );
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
        let bytes = |hex: &str| -> Vec<serde_json::Value> {
            data_encoding::HEXLOWER
                .decode(hex.as_bytes())
                .unwrap()
                .iter()
                .map(|byte| (*byte).into())
                .collect()
        };
        let download = serde_json::json!({ "target": { "dm": [bytes(&dm)] } });
        assert_eq!(
            target_from_payload(&TargetSpec::Download("target"), &InvokeBody::Json(download))
                .expect("the download's direct target")
                .kind(),
            ChatLockKind::Dm
        );
        let download = serde_json::json!({ "target": { "space": [bytes(&room)] } });
        assert_eq!(
            target_from_payload(&TargetSpec::Download("target"), &InvokeBody::Json(download))
                .expect("the download's room target")
                .kind(),
            ChatLockKind::Room
        );
    }

    /// #173 B2, C-3: background commands do not keep the session alive. The old guard recorded
    /// activity on every command, so a status read every few minutes kept the view open for ever.
    #[tokio::test(start_paused = true)]
    async fn background_commands_do_not_keep_the_session_alive() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state
            .create_account_with_password(Some("gate-pass".to_owned()))
            .await
            .unwrap();
        let peer = crate::state::encode_id(&[7; 32]);
        state
            .chat_lock_set(
                &format!("dm:{peer}"),
                true,
                crate::state::ChatLockGate {
                    password: Some("gate-pass".to_owned()),
                    use_password: true,
                    reason: String::new(),
                },
            )
            .await
            .unwrap();
        state.chat_lock_set_session_for_test(true);
        let free = InvokeBody::Json(serde_json::json!({}));
        let target = InvokeBody::Json(serde_json::json!({ "peerAccountId": peer }));

        assert_eq!(
            before_command(&state, "chat_lock_status", &free, &HeaderMap::new()),
            Decision::Pass
        );
        assert_eq!(
            before_command(&state, "send_direct_message", &target, &HeaderMap::new()),
            Decision::Pass,
            "the session is open"
        );
        tokio::time::advance(std::time::Duration::from_secs(4 * 60)).await;
        assert_eq!(
            before_command(&state, "chat_lock_status", &free, &HeaderMap::new()),
            Decision::Pass
        );
        assert_eq!(
            before_command(&state, "send_direct_message", &target, &HeaderMap::new()),
            Decision::Pass
        );
        tokio::time::advance(std::time::Duration::from_millis(
            crate::state::CHAT_LOCK_IDLE_MS - 4 * 60 * 1_000 + 1,
        ))
        .await;

        assert!(
            !state.chat_lock_session_open(),
            "background commands must not extend the session"
        );
    }

    /// DI-1: the Storage commands list or change a chat's files without naming it, so each redacts.
    #[test]
    fn storage_commands_are_redacted_not_free() {
        for name in [
            "storage_snapshot",
            "storage_delete",
            "storage_yapp_delete",
            "storage_unshare",
            "storage_prune",
        ] {
            assert!(!FREE.contains(&name), "{name}");
            assert!(REDACTED.contains(&name), "{name}");
        }
    }
}
