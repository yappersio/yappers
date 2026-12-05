//! System notifications that hear their click (test round 1, T5 follow-up).
//!
//! `tauri-plugin-notification` shows a desktop notification and tells the app nothing more of it:
//! no click reaches the app. So the frontend asks for its notifications here
//! (`show_system_notification`), each with an opaque target of its own, and the platform decides
//! what a click can do:
//!
//! - **Windows** raises the toast itself (WinRT, `Windows.UI.Notifications`) and hears its
//!   activation. A click brings the main window forward (`show_main_window`, which also shows it
//!   again from the tray) and sends the frontend the `notification-clicked` event, carrying the
//!   target the notification was asked for with; the frontend opens the conversation it names. The
//!   toast is attributed to the identifier the installer put on the Start menu shortcut
//!   (`single_instance::unscoped_identifier`), else, from a build tree, to PowerShell's, as the
//!   plugin does. Only a toast that is still on screen hears its click. One left in the action
//!   center is activated by the system through that shortcut: the second instance hands over to
//!   the running one, which shows the window (`tauri-plugin-single-instance`), and no
//!   conversation opens.
//! - **macOS and Linux** keep the plugin. The notification shows; a click does what the system
//!   does, and on macOS that activates the app, which shows its window again
//!   (`window_lifecycle`'s reopen). The target is dropped: the plugin hears no click there.
//!
//! The command never fails the caller: a notification that cannot be shown is logged, as it is
//! not an app error.

use tauri::{AppHandle, Manager};

use crate::state::DesktopState;
use hub_store::ChatLockTarget;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationHistory {
    account_id: String,
    target: Conversation,
}

#[derive(serde::Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Conversation {
    Direct {
        peer_account_id: String,
    },
    Channel {
        space_id: String,
        channel_id: String,
    },
}

/// The chat a notification names, when its id is a canonical 64-hex id.
fn locked_target(conversation: &Conversation) -> Option<ChatLockTarget> {
    fn id(value: &str) -> Option<[u8; 32]> {
        let bytes = data_encoding::HEXLOWER.decode(value.as_bytes()).ok()?;
        let bytes: [u8; 32] = bytes.try_into().ok()?;
        (crate::state::encode_id(&bytes) == value).then_some(bytes)
    }
    match conversation {
        Conversation::Direct { peer_account_id } => id(peer_account_id)
            .map(hub_core::ids::AccountId::from_bytes)
            .map(ChatLockTarget::dm),
        Conversation::Channel { space_id, .. } => id(space_id)
            .map(hub_core::ids::RoomId::from_bytes)
            .map(ChatLockTarget::room),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ToastKey {
    group: String,
    tag: String,
}

impl NotificationHistory {
    fn key(&self) -> Option<ToastKey> {
        let valid = |id: &str| {
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
        };
        if !valid(&self.account_id) {
            return None;
        }
        let mut hash = blake3::Hasher::new();
        hash.update(self.account_id.as_bytes());
        hash.update(b"\0");
        match &self.target {
            Conversation::Direct { peer_account_id } if valid(peer_account_id) => {
                hash.update(b"direct\0");
                hash.update(peer_account_id.as_bytes());
            }
            Conversation::Channel {
                space_id,
                channel_id,
            } if valid(space_id) && valid(channel_id) => {
                hash.update(b"channel\0");
                hash.update(space_id.as_bytes());
                hash.update(b"\0");
                hash.update(channel_id.as_bytes());
            }
            _ => return None,
        }
        // Short opaque keys fit Windows' history identifiers without publishing raw IDs.
        Some(ToastKey {
            group: blake3::hash(self.account_id.as_bytes()).to_hex()[..16].to_owned(),
            tag: hash.finalize().to_hex()[..16].to_owned(),
        })
    }
}

/// The event a click sends: the target the notification was asked for with, as text.
#[cfg(windows)]
pub(crate) const NOTIFICATION_CLICKED_EVENT: &str = "notification-clicked";

/// The Linux notification handles this process showed. notify-rust closes a notice only through
/// the handle its `show` returns, so retraction needs them kept.
#[cfg(target_os = "linux")]
static LINUX_SHOWN: std::sync::Mutex<std::collections::VecDeque<notify_rust::NotificationHandle>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

/// The longest title and body, in characters. The frontend cuts both far shorter; this bounds what
/// a call can ask.
const MAX_TEXT_CHARS: usize = 512;

/// The longest target, in bytes; a longer one is dropped and the notification has no click.
const MAX_TARGET_BYTES: usize = 1_024;

/// PowerShell's application id, which a toast from a build tree borrows: Windows shows a toast
/// only for an application it knows, and an unpackaged build has no shortcut of its own.
#[cfg(any(windows, test))]
const POWERSHELL_APP_ID: &str =
    "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";

/// Shows a system notification with `title` and `body`. `target`, when it has one, is what a click
/// gives back through the `notification-clicked` event (see the module doc).
#[tauri::command]
pub fn show_system_notification(
    app: AppHandle,
    title: String,
    body: String,
    target: Option<String>,
    history: Option<NotificationHistory>,
    copy: crate::background_notify::ChatLockNoticeCopy,
) {
    let mut title = clip(&title);
    let mut body = clip(&body);
    let mut target = bounded_target(target);
    let state = crate::account_host::current(app.app_handle());
    // A click names a conversation of the account that showed this notice, never another's.
    let session_id = state.as_ref().map_or(0, |state| state.event_session_id());
    // #173: a notification for a locked chat is rewritten here whatever the webview sent; with
    // the entry hidden it also loses its click target.
    if let Some(state) = state.as_ref()
        && let Some((locked_title, locked_body, locked_target)) =
            locked_rewrite(state, history.as_ref(), target.clone(), &copy)
    {
        (title, body, target) = (locked_title, locked_body, locked_target);
    }
    // This entire branch (including its env name and plaintext writer) is
    // absent from product builds, rather than relying on an unset env var.
    #[cfg(feature = "runtime-e2e")]
    if let Some(path) = std::env::var_os("HUB_E2E_NOTIFICATION_LOG").filter(|p| !p.is_empty()) {
        if let Err(error) = crate::runtime_e2e::capture_notice(
            std::path::Path::new(&path),
            &title,
            &body,
            target.as_deref(),
        ) {
            eprintln!("Runtime notification capture failed: {error}");
        }
        return;
    }
    tracing::info!(clickable = target.is_some(), "system notification: shown");
    show(
        &app,
        &title,
        &body,
        target,
        history.and_then(|history| history.key()),
        session_id,
    );
}

/// Shows a host-built notice for a light runtime: the same platform path a page notice takes,
/// with no click target and no history key, because no page of that account is open.
pub(crate) fn show_host_notice(app: &AppHandle, title: &str, body: &str) {
    show(app, &clip(title), &clip(body), None, None, 0);
}

/// Presentation only: no store/read marker is changed by clearing notification history.
#[tauri::command]
pub fn clear_system_notifications(app: AppHandle, history: NotificationHistory) {
    dismiss(&app, history);
}

/// Dismisses this device's delivered notices of `history`'s conversation: after a read here
/// ([`clear_system_notifications`]) or a sibling's that moved this device's read state
/// ([`dismiss_read_elsewhere`], owner decision 2026-11-21). Windows removes the conversation's
/// toasts. macOS and Linux keep theirs: the plugin that shows them keeps no handle to remove one
/// by. The phones dismiss theirs in `reads_elsewhere`.
pub(crate) fn dismiss(app: &AppHandle, history: NotificationHistory) {
    let Some(key) = history.key() else {
        return;
    };
    #[cfg(windows)]
    {
        let exe_directory = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
        let app_id = toast_app_id(&app.config().identifier, exe_directory.as_deref());
        if app
            .run_on_main_thread(move || {
                use windows::{UI::Notifications::ToastNotificationManager, core::HSTRING};
                let removed = ToastNotificationManager::History().and_then(|history| {
                    history.RemoveGroupedTagWithId(
                        &HSTRING::from(key.tag),
                        &HSTRING::from(key.group),
                        &HSTRING::from(app_id),
                    )
                });
                if removed.is_err() {
                    tracing::warn!("desktop notification history could not be cleared");
                }
            })
            .is_err()
        {
            tracing::warn!("desktop notification history cleanup could not be queued");
        }
    }
    #[cfg(not(windows))]
    let _ = (app, key);
}

/// A sibling device read the conversation `read` names (`reads_elsewhere`): dismiss its notices.
pub(crate) fn dismiss_read_elsewhere(
    app: &AppHandle,
    account: hub_core::ids::AccountId,
    read: hub_app::ReadElsewhere,
) {
    dismiss(app, read_history(account, read));
}

/// The notification history a sibling's read names, keyed as the page keys its notices.
fn read_history(
    account: hub_core::ids::AccountId,
    read: hub_app::ReadElsewhere,
) -> NotificationHistory {
    use crate::state::encode_id;
    NotificationHistory {
        account_id: encode_id(account.as_bytes()),
        target: match read {
            hub_app::ReadElsewhere::Direct { peer_account_id } => Conversation::Direct {
                peer_account_id: encode_id(peer_account_id.as_bytes()),
            },
            hub_app::ReadElsewhere::Channel {
                room_id,
                channel_id,
            } => Conversation::Channel {
                space_id: encode_id(room_id.as_bytes()),
                channel_id: encode_id(channel_id.as_bytes()),
            },
        },
    }
}

/// Removes every delivered notification of this app on every platform: a lock, a wipe or a
/// swap must not leave readable notices in the tray, Action Center, notification centre or
/// Android shade after the app has hidden the content.
pub(crate) fn retract_all(app: &AppHandle) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    clear_all_delivered(app);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = app;
        crate::push_commands::clear_delivered_notifications();
    }
}

/// Removes every delivered notification of this app: a swap must not leave the old
/// account's notices in the tray or Action Center.
pub(crate) fn clear_all_delivered(app: &AppHandle) {
    #[cfg(windows)]
    {
        let exe_directory = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
        let app_id = toast_app_id(&app.config().identifier, exe_directory.as_deref());
        if app
            .run_on_main_thread(move || {
                use windows::UI::Notifications::ToastNotificationManager;
                use windows::core::HSTRING;
                if let Ok(history) = ToastNotificationManager::History()
                    && let Err(error) = history.ClearWithId(&HSTRING::from(app_id))
                {
                    tracing::warn!(%error, "delivered notifications could not be cleared");
                }
            })
            .is_err()
        {
            tracing::warn!("delivered notification cleanup could not be queued");
        }
    }
    #[cfg(target_os = "macos")]
    {
        // The plugin shows through NSUserNotificationCenter on this platform: its centre
        // owns this app's delivered notices and can remove them all.
        if app
            .run_on_main_thread(clear_macos_delivered_notifications)
            .is_err()
        {
            tracing::warn!("delivered notification cleanup could not be queued");
        }
    }
    #[cfg(target_os = "linux")]
    {
        let mut shown = LINUX_SHOWN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for handle in shown.drain(..) {
            handle.close();
        }
        let _ = app;
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    let _ = app;
}

/// Removes every delivered notification this app put in Notification Center.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn clear_macos_delivered_notifications() {
    use objc2::{ClassType, msg_send, rc::Retained};
    use objc2_foundation::NSUserNotificationCenter;

    // The centre is nil for a process without a bundle identifier (an unbundled dev or
    // e2e binary); the generated binding assumes non-null and would panic.
    let center: Option<Retained<NSUserNotificationCenter>> = unsafe {
        msg_send![
            NSUserNotificationCenter::class(),
            defaultUserNotificationCenter
        ]
    };
    if let Some(center) = center {
        center.removeAllDeliveredNotifications();
    }
}

/// `text` cut at [`MAX_TEXT_CHARS`] characters.
fn clip(text: &str) -> String {
    text.chars().take(MAX_TEXT_CHARS).collect()
}

/// The webview's content-free words when they are usable: not blank and short.
fn content_free(words: &str) -> Option<&str> {
    let words = words.trim();
    (!words.is_empty() && words.chars().count() <= 256).then_some(words)
}

/// The whole locked-notice decision. H6: while the app is locked every notice is the locked
/// app's, with no click target, whatever the webview sent: the notice engine already sends that
/// one, and the host keeps it so even when a caller does not (`state/app_lock.rs`: a locked app's
/// notifications carry no content). #173: otherwise the chat the notification names, whether it
/// is locked, and the host's own content-free words. A locked chat is rewritten whatever the
/// session's state, because a toast outlives the Locked view.
fn locked_rewrite(
    state: &DesktopState,
    history: Option<&NotificationHistory>,
    target: Option<String>,
    copy: &crate::background_notify::ChatLockNoticeCopy,
) -> Option<(String, String, Option<String>)> {
    let notice = content_free(&copy.notice_one).unwrap_or("New message");
    if state.app_ui_locked() {
        let body = content_free(&copy.app_locked).unwrap_or(notice);
        return Some(("Yappers".to_owned(), body.to_owned(), None));
    }
    let locked = history
        .and_then(|history| locked_target(&history.target))
        .or_else(|| {
            target
                .as_deref()
                .and_then(|target| serde_json::from_str::<Conversation>(target).ok())
                .and_then(|conversation| locked_target(&conversation))
        })?;
    if !state.chat_lock_is_locked(locked) {
        return None;
    }
    Some(locked_notice(
        target,
        state.chat_lock_entry_hidden(),
        notice,
    ))
}

/// #173: a locked chat's notice, whatever the webview asked for; its click target survives only
/// while the Locked chats entry is visible.
fn locked_notice(
    target: Option<String>,
    entry_hidden: bool,
    notice_one: &str,
) -> (String, String, Option<String>) {
    (
        "Yappers".to_owned(),
        notice_one.to_owned(),
        if entry_hidden { None } else { target },
    )
}

/// `target` when it fits [`MAX_TARGET_BYTES`]; a longer one is dropped, and its notification is
/// shown without a click to hear.
fn bounded_target(target: Option<String>) -> Option<String> {
    target.filter(|target| target.len() <= MAX_TARGET_BYTES)
}

/// The toast XML for `title` and `body`: two lines of text and no sound of its own, because Hub
/// plays its own.
#[cfg(any(windows, test))]
fn toast_xml(title: &str, body: &str) -> String {
    format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text>\
         </binding></visual><audio silent=\"true\"/></toast>",
        escape_xml(title),
        escape_xml(body)
    )
}

/// `text` as XML character data: the five reserved characters escaped and the characters XML 1.0
/// does not allow left out, which the parser would refuse and lose the whole toast for.
#[cfg(any(windows, target_os = "linux", test))]
fn escape_xml(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\t' | '\n' | '\r' => escaped.push(character),
            character if character < ' ' || matches!(character, '\u{fffe}' | '\u{ffff}') => {}
            character => escaped.push(character),
        }
    }
    escaped
}

/// The application id a toast is attributed to: `identifier` without its data directory's suffix,
/// else PowerShell's from a cargo build tree (`exe_directory` named `debug` or `release`).
#[cfg(any(windows, test))]
fn toast_app_id(identifier: &str, exe_directory: Option<&std::path::Path>) -> String {
    let in_build_tree = exe_directory
        .and_then(std::path::Path::file_name)
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|name| matches!(name, "debug" | "release"));
    if in_build_tree {
        POWERSHELL_APP_ID.to_owned()
    } else {
        crate::single_instance::unscoped_identifier(identifier).to_owned()
    }
}

#[cfg(windows)]
fn show(
    app: &AppHandle,
    title: &str,
    body: &str,
    target: Option<String>,
    history: Option<ToastKey>,
    session_id: u64,
) {
    let exe_directory = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
    let app_id = toast_app_id(&app.config().identifier, exe_directory.as_deref());
    let xml = toast_xml(title, body);
    let clicked = app.clone();
    // WinRT belongs on a thread that has entered COM, which the main thread has.
    let queued = app.run_on_main_thread(move || {
        let on_click = move || activate(&clicked, target.as_deref(), session_id);
        if let Err(error) = toast::show(&app_id, &xml, history.as_ref(), on_click) {
            tracing::warn!(%error, "system notification: not shown");
        }
    });
    if let Err(error) = queued {
        tracing::warn!(%error, "system notification: not queued");
    }
}

/// A click on a toast: the window comes forward, and the frontend hears which conversation the
/// toast named.
#[cfg(windows)]
fn activate(app: &AppHandle, target: Option<&str>, session_id: u64) {
    crate::window_lifecycle::show_main_window(app);
    if let Some(target) = target {
        crate::account_events::emit_account(app, session_id, NOTIFICATION_CLICKED_EVENT, target);
    }
}

/// The body as character data: the Desktop Notifications spec lets a server read it as markup
/// (links, bold, images), so a peer's or a Yapp's words must never reach it as written.
#[cfg(any(target_os = "linux", test))]
fn linux_body_text(body: &str) -> String {
    escape_xml(body)
}

/// Linux: the plugin drops the handle its backend returns, so a delivered notice could never
/// be retracted. Keep the handle here; a click still does what the desktop does.
#[cfg(target_os = "linux")]
fn show(
    app: &AppHandle,
    title: &str,
    body: &str,
    _target: Option<String>,
    _history: Option<ToastKey>,
    _session_id: u64,
) {
    let app = app.clone();
    let (title, body) = (title.to_owned(), linux_body_text(body));
    tauri::async_runtime::spawn(async move {
        let shown = notify_rust::Notification::new()
            .summary(&title)
            .body(&body)
            .show();
        match shown {
            Ok(handle) => {
                let mut shown = LINUX_SHOWN
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                shown.push_back(handle);
                while shown.len() > 64 {
                    if let Some(old) = shown.pop_front() {
                        old.close();
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, app = %app.package_info().name, "system notification: not shown");
            }
        }
    });
}

/// The plugin's notification, which hears no click on this platform (see the module doc).
#[cfg(all(not(windows), not(target_os = "linux")))]
fn show(
    app: &AppHandle,
    title: &str,
    body: &str,
    _target: Option<String>,
    _history: Option<ToastKey>,
    _session_id: u64,
) {
    use tauri_plugin_notification::NotificationExt;

    let shown = app.notification().builder().title(title).body(body).show();
    if let Err(error) = shown {
        tracing::warn!(%error, "system notification: not shown");
    }
}

#[cfg(windows)]
mod toast {
    use windows::{
        Data::Xml::Dom::XmlDocument,
        Foundation::TypedEventHandler,
        UI::Notifications::{ToastNotification, ToastNotificationManager},
        core::{HSTRING, IInspectable, Result},
    };

    /// Shows the toast `xml` describes for the application `app_id`. `on_click` runs on the
    /// thread the system hears each activation on, for as long as the toast is on screen.
    pub(super) fn show(
        app_id: &str,
        xml: &str,
        history: Option<&super::ToastKey>,
        on_click: impl Fn() + Send + 'static,
    ) -> Result<()> {
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        if let Some(key) = history {
            toast.SetGroup(&HSTRING::from(key.group.as_str()))?;
            toast.SetTag(&HSTRING::from(key.tag.as_str()))?;
        }
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_, _| {
                on_click();
                Ok(())
            },
        ))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))?.Show(&toast)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// The identifier the build is configured with, which the installer's shortcut carries.
    const CONFIGURED: &str = "computer.iroh.hub";

    #[test]
    fn history_keys_are_opaque_and_separate_accounts_and_conversations() {
        let inputs = [
            serde_json::json!({"accountId":"owner", "target":{"kind":"direct", "peerAccountId":"peer"}}),
            serde_json::json!({"accountId":"other", "target":{"kind":"direct", "peerAccountId":"peer"}}),
            serde_json::json!({"accountId":"owner", "target":{"kind":"direct", "peerAccountId":"other-peer"}}),
            serde_json::json!({"accountId":"owner", "target":{"kind":"channel", "spaceId":"space", "channelId":"channel"}}),
            serde_json::json!({"accountId":"owner", "target":{"kind":"channel", "spaceId":"other-space", "channelId":"channel"}}),
        ];
        let keys: Vec<_> = inputs
            .into_iter()
            .map(|input| {
                serde_json::from_value::<NotificationHistory>(input)
                    .unwrap()
                    .key()
                    .unwrap()
            })
            .collect();
        assert_eq!(keys[0].group, keys[2].group);
        assert_ne!(keys[0].group, keys[1].group);
        for (index, key) in keys.iter().enumerate() {
            for value in [&key.group, &key.tag] {
                assert_eq!(value.len(), 16);
                assert!(value.bytes().all(|byte| byte.is_ascii_hexdigit()));
            }
            for other in &keys[index + 1..] {
                assert_ne!(key, other);
            }
        }
    }

    /// A sibling's read (owner decision 2026-11-21) names the conversation exactly as the page
    /// keyed its notices, so dismissing it removes those and no other's.
    #[test]
    fn a_siblings_read_dismisses_the_notices_the_page_keyed_for_its_conversation() {
        use hub_core::ids::{AccountId, RoomChannelId, RoomId};
        let account = AccountId::from_bytes([1; 32]);
        let (room, channel, peer) = (
            RoomId::from_bytes([2; 32]),
            RoomChannelId::from_bytes([3; 32]),
            AccountId::from_bytes([4; 32]),
        );
        let hex = |bytes: &[u8]| crate::state::encode_id(bytes);
        let page = |target: serde_json::Value| {
            serde_json::from_value::<NotificationHistory>(
                serde_json::json!({"accountId": hex(account.as_bytes()), "target": target}),
            )
            .unwrap()
        };
        let channel_page = page(serde_json::json!({"kind": "channel",
            "spaceId": hex(room.as_bytes()), "channelId": hex(channel.as_bytes())}));
        let direct_page = page(serde_json::json!({"kind": "direct",
            "peerAccountId": hex(peer.as_bytes())}));
        let channel_read = read_history(
            account,
            hub_app::ReadElsewhere::Channel {
                room_id: room,
                channel_id: channel,
            },
        );
        let direct_read = read_history(
            account,
            hub_app::ReadElsewhere::Direct {
                peer_account_id: peer,
            },
        );
        assert_eq!(channel_read.key(), channel_page.key());
        assert_eq!(direct_read.key(), direct_page.key());
        assert_ne!(channel_read.key(), direct_read.key());
    }

    #[test]
    fn invalid_history_metadata_cannot_select_a_history_entry() {
        for input in [
            serde_json::json!({"accountId":"", "target":{"kind":"direct", "peerAccountId":"peer"}}),
            serde_json::json!({"accountId":"owner", "target":{"kind":"direct", "peerAccountId":"p".repeat(129)}}),
            serde_json::json!({"accountId":"owner", "target":{"kind":"channel", "spaceId":"../space", "channelId":"channel"}}),
        ] {
            assert!(
                serde_json::from_value::<NotificationHistory>(input)
                    .unwrap()
                    .key()
                    .is_none()
            );
        }
    }

    #[test]
    fn a_title_and_a_body_are_cut_at_their_bound_on_a_character() {
        assert_eq!(clip("short"), "short");
        assert_eq!(clip(""), "");
        let long = "x".repeat(MAX_TEXT_CHARS + 40);
        assert_eq!(clip(&long).chars().count(), MAX_TEXT_CHARS);
        // Characters wider than one byte are counted as one and never split.
        let wide = "\u{1F600}".repeat(MAX_TEXT_CHARS + 1);
        assert_eq!(clip(&wide).chars().count(), MAX_TEXT_CHARS);
    }

    #[test]
    fn a_target_past_its_bound_is_dropped_and_the_notification_still_shows() {
        assert_eq!(bounded_target(None), None);
        let fits = "t".repeat(MAX_TARGET_BYTES);
        assert_eq!(bounded_target(Some(fits.clone())), Some(fits));
        assert_eq!(bounded_target(Some("t".repeat(MAX_TARGET_BYTES + 1))), None);
        // The bound is in bytes: half as many two-byte characters fill it, one more overflows.
        let wide = "\u{e9}".repeat(MAX_TARGET_BYTES / 2);
        assert_eq!(bounded_target(Some(wide.clone())), Some(wide));
        let overflowing = "\u{e9}".repeat(MAX_TARGET_BYTES / 2 + 1);
        assert_eq!(bounded_target(Some(overflowing)), None);
    }

    #[test]
    fn text_reaches_the_toast_as_character_data_and_never_as_markup() {
        let xml = toast_xml("Atlas > #general", "<b>hi</b> & \"bye\" it's");
        assert!(xml.contains("<text>Atlas &gt; #general</text>"));
        let escaped = "<text>&lt;b&gt;hi&lt;/b&gt; &amp; &quot;bye&quot; it&apos;s</text>";
        assert!(xml.contains(escaped));
        // Two text lines and a silent toast: nothing of the words became an element.
        assert_eq!(xml.matches("<text>").count(), 2);
        let opening = "<toast><visual><binding template=\"ToastGeneric\">";
        assert!(xml.starts_with(opening));
        assert!(xml.ends_with("<audio silent=\"true\"/></toast>"));
    }

    #[test]
    fn characters_xml_forbids_are_left_out_and_whitespace_stays() {
        assert_eq!(escape_xml("a\u{0}b\u{7}c\u{1b}d"), "abcd");
        assert_eq!(escape_xml("a\tb\nc\rd"), "a\tb\nc\rd");
        assert_eq!(escape_xml("a\u{fffe}b\u{ffff}c"), "abc");
        assert_eq!(
            escape_xml("Caner'in \u{1F5A5} caf\u{e9}"),
            "Caner&apos;in \u{1F5A5} caf\u{e9}"
        );
    }

    #[test]
    fn an_installed_app_is_attributed_to_the_configured_identifier() {
        let scoped = "computer.iroh.hub.d0123456789abcdef01234567";
        let installed = Path::new("C:\\Users\\user\\AppData\\Local\\Hub");
        assert_eq!(toast_app_id(scoped, Some(installed)), CONFIGURED);
        assert_eq!(toast_app_id(scoped, None), CONFIGURED);
        assert_eq!(toast_app_id(CONFIGURED, Some(installed)), CONFIGURED);
    }

    #[test]
    fn a_build_tree_borrows_powershells_identifier_like_the_plugin() {
        let scoped = "computer.iroh.hub.d0123456789abcdef01234567";
        for directory in ["target/debug", "target/release", "C:/cargo-target/debug"] {
            assert_eq!(
                toast_app_id(scoped, Some(Path::new(directory))),
                POWERSHELL_APP_ID,
                "{directory}"
            );
        }
        // A directory that only ends like one is not a profile directory.
        assert_eq!(
            toast_app_id(scoped, Some(Path::new("C:/Program Files/Hub/debugger"))),
            CONFIGURED
        );
    }

    /// #173 test 4: a locked chat's notice never keeps the marker the webview sent, and a hidden
    /// entry loses the click target.
    #[test]
    fn a_locked_chat_notice_replaces_the_words_and_drops_a_hidden_target() {
        let target = Some("{\"kind\":\"direct\",\"peerAccountId\":\"peer\"}".to_owned());
        let (title, body, kept) = locked_notice(target.clone(), false, "Yeni mesaj");
        assert_eq!(title, "Yappers");
        assert_eq!(body, "Yeni mesaj");
        assert!(!body.contains("MARKER"));
        assert_eq!(kept, target);
        let (_, _, hidden) = locked_notice(target, true, "New message");
        assert_eq!(hidden, None);
    }

    /// #173 R4-4: a locked notice is rewritten while the session is OPEN, keeps no webview
    /// words, and loses its click target only when the entry is hidden.
    #[tokio::test]
    async fn a_locked_notice_is_rewritten_while_the_session_is_open_and_hidden_loses_its_target() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state.chat_lock_set_session_for_test(true);
        let peer = crate::state::encode_id(&[7; 32]);
        state
            .chat_lock_set(
                &format!("dm:{peer}"),
                true,
                crate::state::ChatLockGate {
                    password: None,
                    use_password: true,
                    reason: String::new(),
                },
            )
            .await
            .unwrap();
        let history: NotificationHistory = serde_json::from_value(serde_json::json!({
            "accountId": "owner",
            "target": {"kind": "direct", "peerAccountId": peer}
        }))
        .unwrap();
        let target = Some(format!(
            "{{\"kind\":\"direct\",\"peerAccountId\":\"{peer}\",\"MARKER\":1}}"
        ));
        let copy = crate::background_notify::ChatLockNoticeCopy {
            notice_one: "Yeni mesaj".to_owned(),
            notice_many: "Yeni mesajlar".to_owned(),
            ..Default::default()
        };

        let (title, body, kept) =
            locked_rewrite(&state, Some(&history), target.clone(), &copy).unwrap();

        assert_eq!(title, "Yappers");
        assert_eq!(body, "Yeni mesaj");
        assert!(!body.contains("MARKER"));
        assert_eq!(kept, target);

        let empty = crate::background_notify::ChatLockNoticeCopy {
            notice_one: "   ".to_owned(),
            notice_many: String::new(),
            ..Default::default()
        };
        assert_eq!(
            locked_rewrite(&state, Some(&history), target.clone(), &empty)
                .unwrap()
                .1,
            "New message"
        );
        let over_long = crate::background_notify::ChatLockNoticeCopy {
            notice_one: "x".repeat(257),
            notice_many: String::new(),
            ..Default::default()
        };
        assert_eq!(
            locked_rewrite(&state, Some(&history), target.clone(), &over_long)
                .unwrap()
                .1,
            "New message"
        );

        state.chat_lock_set_code(Some("kilit-1234")).await.unwrap();
        state.chat_lock_set_entry_hidden(true).await.unwrap();
        assert_eq!(
            locked_rewrite(&state, Some(&history), target, &copy)
                .unwrap()
                .2,
            None
        );
    }

    /// H6: while the app is locked every notice is content-free and opens nothing, whatever the
    /// webview sent and whether or not its chat is locked.
    #[tokio::test]
    async fn an_app_lock_makes_every_notice_content_free() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(directory.path())).unwrap();
        state
            .create_account_with_password(Some("app password".to_owned()))
            .await
            .unwrap();
        let peer = crate::state::encode_id(&[7; 32]);
        let history: NotificationHistory = serde_json::from_value(serde_json::json!({
            "accountId": "owner",
            "target": {"kind": "direct", "peerAccountId": peer}
        }))
        .unwrap();
        let target = Some(format!(
            "{{\"kind\":\"direct\",\"peerAccountId\":\"{peer}\"}}"
        ));
        let copy = crate::background_notify::ChatLockNoticeCopy {
            notice_one: "Yeni mesaj".to_owned(),
            notice_many: "Yeni mesajlar".to_owned(),
            ..Default::default()
        };
        state.app_lock().unwrap();
        assert_eq!(
            locked_rewrite(&state, Some(&history), target.clone(), &copy),
            Some(("Yappers".to_owned(), "Yeni mesaj".to_owned(), None))
        );
        // A notice that names no conversation is still rewritten.
        assert_eq!(
            locked_rewrite(&state, None, None, &copy),
            Some(("Yappers".to_owned(), "Yeni mesaj".to_owned(), None))
        );
        // The locked app's own words win when the webview sends them.
        let words = crate::background_notify::ChatLockNoticeCopy {
            app_locked: "Yeni bir şey var.".to_owned(),
            ..copy.clone()
        };
        assert_eq!(
            locked_rewrite(&state, Some(&history), target, &words),
            Some(("Yappers".to_owned(), "Yeni bir şey var.".to_owned(), None))
        );
    }

    /// #173: a notification target names a chat only when its id is canonical.
    #[test]
    fn a_locked_notice_target_reads_dm_and_group_ids() {
        let peer = crate::state::encode_id(&[7; 32]);
        let direct: Conversation =
            serde_json::from_value(serde_json::json!({"kind":"direct","peerAccountId":peer}))
                .unwrap();
        assert_eq!(
            locked_target(&direct).map(|target| target.kind()),
            Some(hub_store::ChatLockKind::Dm)
        );
        let room = crate::state::encode_id(&[8; 32]);
        let channel: Conversation = serde_json::from_value(serde_json::json!({
            "kind":"channel", "spaceId":room, "channelId":crate::state::encode_id(&[9; 32])
        }))
        .unwrap();
        assert_eq!(
            locked_target(&channel).map(|target| target.kind()),
            Some(hub_store::ChatLockKind::Room)
        );
    }

    /// DI-2: on Linux the body is character data, never markup.
    #[test]
    fn the_linux_body_is_escaped_as_text() {
        assert_eq!(
            linux_body_text(r#"<a href="https://evil.example">sign in</a> & <b>x</b>"#),
            "&lt;a href=&quot;https://evil.example&quot;&gt;sign in&lt;/a&gt; &amp; &lt;b&gt;x&lt;/b&gt;"
        );
    }
}
