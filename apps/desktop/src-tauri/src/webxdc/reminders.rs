//! The host half of Yapp permissions and reminders (`notify.rs` holds the rules): the commands
//! the open gate, App info and Settings call, the facts a view's bridge needs, and the one
//! scheduler task per account that fires due reminders.
//!
//! Firing: the task sleeps until the next reminder is due, waking at least every
//! [`MAX_SLEEP`] so a clock jump or a device sleep is seen soon, and at once when the reminders
//! change. Due reminders go to the main window as one event, where the notification settings,
//! mutes and locks decide what shows (`app/notifications/yappReminders.ts`). On Android, while the
//! webview is paused, `background_notify` shows them natively under the same rules. iOS has no
//! background run: what comes due while the app is suspended fires (or joins the missed summary)
//! when it runs again.

use std::{sync::Arc, time::Duration};

use hub_store::{WebxdcInstance, WebxdcPlace};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::{
    account_host::Active,
    command_error::CommandError,
    state::{DesktopState, encode_id},
};

use super::{
    archive::YappPermission,
    notify::{Due, PermissionState, Reminder, ReminderTarget},
};

/// The main window event with the reminders that came due.
pub(crate) const DUE_EVENT: &str = "yapp-reminders-due";
/// The longest the scheduler sleeps without looking at the clock again.
const MAX_SLEEP: Duration = Duration::from_secs(30);
/// The most app names a missed summary names.
///
/// bound: object -- the shape of one summary.
const MAX_SUMMARY_APPS: usize = 3;

/// What the bridge of one open view knows about its Yapp.
#[derive(Clone, Debug)]
pub(crate) struct YappFacts {
    pub(crate) identity: String,
    pub(crate) name: String,
    /// The manifest asks for `notifications`: only then does the page get the API.
    pub(crate) wants_notifications: bool,
    pub(crate) target: ReminderTarget,
}

/// The conversation an instance lives in, as a reminder's tap opens it.
pub(crate) fn reminder_target(record: &WebxdcInstance) -> ReminderTarget {
    match record.place {
        WebxdcPlace::Dm {
            peer,
            message_delivery_id,
        } => ReminderTarget::Direct {
            peer_account_id: encode_id(peer.as_bytes()),
            message: encode_id(message_delivery_id.as_bytes()),
        },
        WebxdcPlace::Channel {
            room_id,
            channel_id,
            create_operation_id,
            ..
        } => ReminderTarget::Channel {
            space_id: encode_id(room_id.as_bytes()),
            channel_id: encode_id(channel_id.as_bytes()),
            message: encode_id(create_operation_id.as_bytes()),
        },
        WebxdcPlace::AppRoom {
            room_id,
            channel_id,
            bundle_create,
            ..
        } => ReminderTarget::Channel {
            space_id: encode_id(room_id.as_bytes()),
            channel_id: encode_id(channel_id.as_bytes()),
            message: encode_id(bundle_create.as_bytes()),
        },
    }
}

/// The facts of the Yapp `record` runs with `permissions` declared, named `name`.
pub(crate) fn yapp_facts(
    state: &DesktopState,
    record: &WebxdcInstance,
    name: &str,
    permissions: &[YappPermission],
) -> YappFacts {
    YappFacts {
        identity: crate::my_yapps::yapp_identity(state, &record.bundle_hash),
        name: name.to_owned(),
        wants_notifications: permissions.contains(&YappPermission::Notifications),
        target: reminder_target(record),
    }
}

/// The `webxdc.notifications` permission the page starts with: none unless the manifest asks.
pub(crate) fn initial_notifications(
    state: &DesktopState,
    facts: &YappFacts,
) -> Option<PermissionState> {
    facts.wants_notifications.then(|| {
        state
            .yapp_notify()
            .read(|document| document.state(&facts.identity, YappPermission::Notifications))
    })
}

fn now_ms() -> u64 {
    hub_core::time::unix_now_ms().unwrap_or(0)
}

fn parse_hash(text: &str) -> Result<[u8; 32], CommandError> {
    data_encoding::HEXLOWER
        .decode(text.as_bytes())
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| CommandError::from_code("webxdc_invalid_request"))
}

fn parse_permission(id: &str) -> Result<YappPermission, CommandError> {
    YappPermission::from_id(id).ok_or_else(|| CommandError::from_code("webxdc_invalid_request"))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PermissionsRequest {
    bundle_hash: String,
}

/// One Yapp's permissions on this device, as the gate and App info read them.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PermissionsDto {
    /// `granted`, `denied`, `prompt` or `off` (the Settings switch is off).
    notifications: PermissionState,
}

/// The permissions this device keeps for the Yapp with `bundle_hash` (through its identity).
#[tauri::command]
pub(crate) fn webxdc_permissions(
    state: Active,
    request: PermissionsRequest,
) -> Result<PermissionsDto, CommandError> {
    let hash = parse_hash(&request.bundle_hash)?;
    let identity = crate::my_yapps::yapp_identity(&state, &hash);
    Ok(PermissionsDto {
        notifications: state
            .yapp_notify()
            .read(|document| document.state(&identity, YappPermission::Notifications)),
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PermissionAnswerRequest {
    bundle_hash: String,
    permission: String,
    allow: bool,
}

/// The person's answer at the open gate, or a switch in App info. A no deletes the Yapp's
/// waiting reminders.
#[tauri::command]
pub(crate) fn webxdc_permission_answer(
    state: Active,
    request: PermissionAnswerRequest,
) -> Result<PermissionsDto, CommandError> {
    let hash = parse_hash(&request.bundle_hash)?;
    let permission = parse_permission(&request.permission)?;
    let identity = crate::my_yapps::yapp_identity(&state, &hash);
    let removed = state.yapp_notify().change(|document| {
        let removed = document.answer(&identity, permission, request.allow);
        (removed, true)
    });
    tracing::info!(allow = request.allow, removed, "Yapp permission answered");
    webxdc_permissions(
        state,
        PermissionsRequest {
            bundle_hash: request.bundle_hash,
        },
    )
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NotificationsSettingDto {
    enabled: bool,
}

/// Settings: "Yapps can send notifications".
#[tauri::command]
pub(crate) fn yapp_notifications_setting(state: Active) -> NotificationsSettingDto {
    NotificationsSettingDto {
        enabled: state.yapp_notify().read(super::notify::Document::enabled),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct NotificationsSettingRequest {
    enabled: bool,
}

/// Turns the Settings switch. Off keeps every answer and waiting reminder but fires none;
/// on again drops what came due meanwhile.
#[tauri::command]
pub(crate) fn yapp_notifications_set_enabled(
    state: Active,
    request: NotificationsSettingRequest,
) -> NotificationsSettingDto {
    let now = now_ms();
    state.yapp_notify().change(|document| {
        document.set_enabled(request.enabled, now);
        ((), true)
    });
    yapp_notifications_setting(state)
}

/// One reminder as the main window shows it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FiredDto {
    instance: String,
    app: String,
    title: String,
    body: String,
    target: ReminderTarget,
}

/// The one summary of late reminders.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MissedDto {
    count: usize,
    /// Up to [`MAX_SUMMARY_APPS`] app names, in the order their reminders were due.
    apps: Vec<String>,
    /// The Yapp's conversation when every missed reminder is from one instance.
    instance: Option<String>,
    target: Option<ReminderTarget>,
}

impl MissedDto {
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) const fn count(&self) -> usize {
        self.count
    }

    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) fn apps(&self) -> &[String] {
        &self.apps
    }

    /// The tap target as the native notice keeps it.
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) fn target_text(&self) -> Option<String> {
        let target = self.target.as_ref()?;
        let instance = self.instance.as_deref()?;
        Some(crate::background_notify::yapp_target(target, instance))
    }
}

/// What [`DUE_EVENT`] carries.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DueEvent {
    /// When the host took them: a window that hears the event much later (a paused webview)
    /// shows them as missed instead of late.
    taken_at_ms: u64,
    fire: Vec<FiredDto>,
    missed: Option<MissedDto>,
}

impl DueEvent {
    pub(crate) fn of(due: &Due, taken_at_ms: u64) -> Option<Self> {
        if due.fire.is_empty() && due.missed.is_empty() {
            return None;
        }
        Some(Self {
            taken_at_ms,
            fire: due
                .fire
                .iter()
                .map(|reminder| FiredDto {
                    instance: reminder.instance.clone(),
                    app: reminder.app.clone(),
                    title: reminder.title.clone(),
                    body: reminder.body.clone(),
                    target: reminder.target.clone(),
                })
                .collect(),
            missed: missed_summary(&due.missed),
        })
    }
}

/// The one summary of `missed`, or none.
pub(crate) fn missed_summary(missed: &[Reminder]) -> Option<MissedDto> {
    let first = missed.first()?;
    let mut apps: Vec<String> = Vec::new();
    for reminder in missed {
        if apps.len() < MAX_SUMMARY_APPS && !apps.contains(&reminder.app) {
            apps.push(reminder.app.clone());
        }
    }
    let one = missed
        .iter()
        .all(|reminder| reminder.instance == first.instance);
    Some(MissedDto {
        count: missed.len(),
        apps,
        instance: one.then(|| first.instance.clone()),
        target: one.then(|| first.target.clone()),
    })
}

/// Takes what is due at `now`, dropping reminders of instances this device no longer holds.
fn take_due(state: &DesktopState, now: u64) -> Due {
    let mut due = state.yapp_notify().change(|document| {
        let before = document.next_due();
        let due = document.take_due(now);
        let changed = before != document.next_due() || !due.fire.is_empty();
        (due, changed)
    });
    let Some(account) = state.event_account_id() else {
        return Due::default();
    };
    let gone = |reminder: &Reminder| {
        matches!(state.webxdc_instance(account, &reminder.instance), Ok(None))
    };
    due.fire.retain(|reminder| !gone(reminder));
    due.missed.retain(|reminder| !gone(reminder));
    due
}

/// The account's reminder scheduler, for as long as its runtime lives.
pub(crate) fn spawn(app: AppHandle, runtime: &Arc<crate::account_host::AccountRuntime>) {
    let state = Arc::clone(runtime.state());
    runtime.spawn("yapp-reminders", async move {
        loop {
            let now = now_ms();
            let due = take_due(&state, now);
            if let Some(event) = DueEvent::of(&due, now) {
                tracing::info!(
                    fired = event.fire.len(),
                    missed = due.missed.len(),
                    "Yapp reminders due"
                );
                deliver(&app, &state, &due, event);
            }
            let wait = state
                .yapp_notify()
                .read(super::notify::Document::next_due)
                .map_or(MAX_SLEEP, |next| {
                    Duration::from_millis(next.saturating_sub(now_ms())).min(MAX_SLEEP)
                });
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = state.yapp_notify().changed() => {}
            }
        }
    });
}

fn deliver(app: &AppHandle, state: &DesktopState, due: &Due, event: DueEvent) {
    #[cfg(target_os = "android")]
    if crate::background_notify::in_background() {
        crate::background_notify::tell_yapp_reminders(state, due);
        return;
    }
    let _ = due;
    crate::account_events::emit_account(app, state.event_session_id(), DUE_EVENT, event);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reminder(instance: &str, app: &str) -> Reminder {
        Reminder {
            instance: instance.to_owned(),
            identity: "hash:a".to_owned(),
            id: "r".to_owned(),
            at_ms: 1,
            title: "t".to_owned(),
            body: String::new(),
            app: app.to_owned(),
            target: ReminderTarget::Channel {
                space_id: "aa".repeat(32),
                channel_id: "bb".repeat(32),
                message: "cc".repeat(32),
            },
        }
    }

    #[test]
    fn nothing_due_sends_no_event() {
        assert!(DueEvent::of(&Due::default(), 5).is_none());
    }

    #[test]
    fn the_missed_summary_is_one_notice_naming_up_to_three_apps() {
        let missed = vec![
            reminder("i1", "Events"),
            reminder("i2", "Poll"),
            reminder("i1", "Events"),
            reminder("i3", "Checklist"),
            reminder("i4", "Chess"),
        ];
        let summary = missed_summary(&missed).unwrap();
        assert_eq!(summary.count, 5);
        assert_eq!(summary.apps, ["Events", "Poll", "Checklist"]);
        assert!(summary.target.is_none());
        let one = missed_summary(&[reminder("i1", "Events"), reminder("i1", "Events")]).unwrap();
        assert_eq!(one.instance.as_deref(), Some("i1"));
        assert!(one.target.is_some());
        let event = DueEvent::of(
            &Due {
                fire: vec![reminder("i1", "Events")],
                missed,
            },
            9,
        )
        .unwrap();
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["takenAtMs"], 9);
        assert_eq!(json["fire"][0]["target"]["kind"], "channel");
        assert_eq!(json["fire"][0]["target"]["spaceId"], "aa".repeat(32));
        assert_eq!(json["missed"]["count"], 5);
    }
}
