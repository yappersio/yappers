//! One guard at the command boundary for the app lock (L15): while the UI is
//! locked, the commands below are refused with `app_locked` before they run,
//! whatever the renderer asks.
//!
//! The list names every command that sends, changes, exports or opens a
//! person's data: messages and their marks, packets, attachments and their
//! exports, Spaces and their invites, friends, devices and backups. Reads are
//! not on it on purpose: a locked app keeps its network, calls and content-free
//! notifications running (`state/app_lock.rs`), and the notification engine
//! reads what arrived. Calls and voice controls stay allowed too, so a ring can
//! be declined or a call hung up from the lock screen.
//!
//! A new command that writes data belongs on this list; the test below keeps
//! every entry a registered command.

use tauri::{Manager, Runtime, ipc::Invoke};

use crate::commands::CommandError;
use crate::state::{AppLockErrorKind, DesktopState, DesktopStateError};

pub(crate) const REFUSED_WHILE_LOCKED: &[&str] = &[
    // Direct messages and packets.
    "send_packet",
    "send_direct_message",
    "pending_sends_put",
    "pending_sends_mark",
    "pending_sends_discard",
    "edit_direct_message",
    "react_to_direct_message",
    "delete_direct_message",
    "send_dm_typing",
    "mark_conversation_read",
    "clear_conversation_history",
    "retry_delivery",
    "cancel_delivery",
    // DM attachments.
    "pick_dm_attachments",
    "add_dropped_dm_attachments",
    "stage_pasted_attachment",
    "dm_send_attachments",
    "dm_export_attachment",
    // Spaces.
    "scoped_create_space",
    "scoped_create_channel",
    "scoped_send_message",
    "scoped_edit_message",
    "scoped_delete_message",
    "scoped_mark_channel_read",
    "scoped_set_typing",
    "scoped_set_reaction",
    "scoped_pin_message",
    "scoped_unpin_message",
    "scoped_create_invite_link",
    "scoped_cancel_invite",
    "scoped_redeem_invite_link",
    // Space attachments.
    "pick_space_attachments",
    "add_dropped_space_attachments",
    "scoped_send_attachments",
    "scoped_export_attachment",
    // Friends and profile.
    "prepare_friend_invite",
    "request_friend",
    "accept_contact",
    "ignore_contact",
    "block_contact",
    "unblock_contact",
    "remove_friend",
    "update_profile",
    // Stored content, devices and backups.
    "remove_download",
    "clear_content_cache",
    "delete_device_messages",
    "revoke_device",
    "remove_devices",
    "export_account_backup",
    "import_account_backup",
    "save_recovery_words",
    "reveal_recovery_words",
];

/// `handler` behind the lock guard.
pub(crate) fn guarded<R: Runtime>(
    handler: impl Fn(Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        if REFUSED_WHILE_LOCKED.contains(&invoke.message.command())
            && invoke
                .message
                .webview()
                .try_state::<DesktopState>()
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

    #[test]
    fn every_refused_command_is_registered_once() {
        let source = include_str!("lib.rs");
        let mut seen = std::collections::BTreeSet::new();
        for command in REFUSED_WHILE_LOCKED {
            assert!(seen.insert(*command), "listed twice: {command}");
            assert!(
                source.contains(&format!("::{command},"))
                    || source.contains(&format!("::{command}\n")),
                "not a registered command: {command}"
            );
        }
    }
}
