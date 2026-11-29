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

use std::{collections::BTreeSet, sync::Arc, time::Duration};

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
    notify::{Due, PermissionState, Reminder, ReminderKey, ReminderTarget},
};

/// The main window event with the reminders that came due.
pub(crate) const DUE_EVENT: &str = "yapp-reminders-due";
/// The longest the scheduler sleeps without looking at the clock again.
const MAX_SLEEP: Duration = Duration::from_secs(30);
/// The most app names a missed summary names.
///
/// bound: object -- the shape of one summary.
const MAX_SUMMARY_APPS: usize = 3;
/// The most Yapps a missed summary lists with their conversation; more are only counted.
///
/// bound: object -- the shape of one summary.
const MAX_SUMMARY_GROUPS: usize = 64;
/// How long a reminder handed to the window waits for its acknowledgement before the next pass
/// offers it again (then late: a missed summary).
const DELIVERY_WAIT: Duration = Duration::from_secs(30);
/// The most reminders one acknowledgement names.
///
/// bound: object -- the shape of one command.
const MAX_ACK_KEYS: usize = 2_048;
/// The name shown for a Yapp whose own name poses as the product.
pub(crate) const NEUTRAL_YAPP_NAME: &str = "Yapp";

/// Whether `name` poses as the product ("Yappers", "YAPPΕRS", "Y4ppers", full-width forms...):
/// compared on a folded skeleton (case, common look-alike letters and digits, full-width forms,
/// doubled letters and anything that is not a letter dropped).
pub(crate) fn poses_as_product(name: &str) -> bool {
    use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
    let mut skeleton = String::new();
    // Compatibility forms (circled, mathematical, full-width letters) and accents fold away first.
    for character in name
        .nfkd()
        .filter(|character| !is_combining_mark(*character))
    {
        let character = match u32::from(character) {
            // Full-width ASCII.
            0xFF01..=0xFF5E => char::from_u32(u32::from(character) - 0xFEE0).unwrap_or(character),
            _ => character,
        };
        let folded = match character.to_lowercase().next().unwrap_or(character) {
            '0' | 'ο' | 'о' | 'ө' => 'o',
            '1' | '|' | 'ı' | 'і' | 'ӏ' | 'l' => 'l',
            '3' | 'е' | 'ε' | 'ё' => 'e',
            '4' | '@' | 'а' | 'α' => 'a',
            '5' | '$' | 'ѕ' => 's',
            'р' | 'ρ' => 'p',
            'у' | 'ү' | 'γ' | 'υ' => 'y',
            'с' | 'ϲ' => 'c',
            'г' => 'r',
            other => other,
        };
        if folded.is_ascii_lowercase() && !skeleton.ends_with(folded) {
            skeleton.push(folded);
        }
    }
    skeleton.contains("yapers")
}

/// The Yapp's name as the host shows it beside its own label: the neutral name when the
/// manifest's name poses as the product.
pub(crate) fn shown_app_name(name: &str) -> String {
    if poses_as_product(name) {
        NEUTRAL_YAPP_NAME.to_owned()
    } else {
        name.to_owned()
    }
}

/// What the bridge of one open view knows about its Yapp.
#[derive(Clone, Debug)]
pub(crate) struct YappFacts {
    pub(crate) identity: String,
    /// The bundle hash, lowercase hex: a grant follows it when the identity changes.
    pub(crate) hash: String,
    /// Already passed through [`shown_app_name`].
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
        hash: data_encoding::HEXLOWER.encode(&record.bundle_hash),
        name: shown_app_name(name),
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
        state.yapp_notify().read(|document| {
            document.state(&facts.identity, &facts.hash, YappPermission::Notifications)
        })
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
        notifications: state.yapp_notify().read(|document| {
            document.state(
                &identity,
                &request.bundle_hash,
                YappPermission::Notifications,
            )
        }),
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
        let removed = document.answer(&identity, &request.bundle_hash, permission, request.allow);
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
    /// The Yapp's own id for the reminder: with `instance`, its acknowledgement key.
    id: String,
    app: String,
    title: String,
    body: String,
    target: ReminderTarget,
}

/// One Yapp's part of a missed summary.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MissedGroup {
    instance: String,
    app: String,
    target: ReminderTarget,
    count: usize,
}

/// The one summary of late reminders, by Yapp, so the window can leave out a muted chat's and
/// keep a locked chat's names off the screen.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MissedDto {
    count: usize,
    /// Up to [`MAX_SUMMARY_GROUPS`] Yapps, in the order their reminders were due; the rest are
    /// only in `count`.
    groups: Vec<MissedGroup>,
}

impl MissedDto {
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) const fn count(&self) -> usize {
        self.count
    }

    /// Up to [`MAX_SUMMARY_APPS`] app names.
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) fn apps(&self) -> Vec<String> {
        let mut apps: Vec<String> = Vec::new();
        for group in &self.groups {
            if apps.len() < MAX_SUMMARY_APPS && !apps.contains(&group.app) {
                apps.push(group.app.clone());
            }
        }
        apps
    }

    /// The tap target as the native notice keeps it: only when one Yapp holds every reminder.
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) fn target_text(&self) -> Option<String> {
        match self.groups.as_slice() {
            [group] if group.count == self.count => Some(crate::background_notify::yapp_target(
                &group.target,
                &group.instance,
            )),
            _ => None,
        }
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
    /// Every reminder the event covers, as `[instance, id]`: the window acknowledges them once
    /// handled (`yapp_reminders_ack`), and only then are they removed.
    keys: Vec<ReminderKey>,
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
                    id: reminder.id.clone(),
                    app: reminder.app.clone(),
                    title: reminder.title.clone(),
                    body: reminder.body.clone(),
                    target: reminder.target.clone(),
                })
                .collect(),
            missed: missed_summary(&due.missed),
            keys: due
                .fire
                .iter()
                .chain(&due.missed)
                .map(Reminder::key)
                .collect(),
        })
    }
}

/// The one summary of `missed`, or none.
pub(crate) fn missed_summary(missed: &[Reminder]) -> Option<MissedDto> {
    if missed.is_empty() {
        return None;
    }
    let mut groups: Vec<MissedGroup> = Vec::new();
    for reminder in missed {
        if let Some(group) = groups
            .iter_mut()
            .find(|group| group.instance == reminder.instance)
        {
            group.count += 1;
        } else if groups.len() < MAX_SUMMARY_GROUPS {
            groups.push(MissedGroup {
                instance: reminder.instance.clone(),
                app: reminder.app.clone(),
                target: reminder.target.clone(),
                count: 1,
            });
        }
    }
    Some(MissedDto {
        count: missed.len(),
        groups,
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AckRequest {
    keys: Vec<ReminderKey>,
}

/// The window handled the reminders of one event (shown, or silenced by its rules): they go.
#[tauri::command]
pub(crate) fn yapp_reminders_ack(state: Active, request: AckRequest) -> Result<(), CommandError> {
    if request.keys.len() > MAX_ACK_KEYS {
        return Err(CommandError::from_code("webxdc_invalid_request"));
    }
    let keys: BTreeSet<ReminderKey> = request.keys.into_iter().collect();
    state.yapp_notify().delivered(&keys);
    Ok(())
}

/// One pass: drops what the switch suppresses and what belongs to an instance this device no
/// longer holds, then what is due and not already on its way.
fn due_now(state: &DesktopState, now: u64) -> Due {
    let store = state.yapp_notify();
    store.change(|document| {
        let dropped = document.drop_due_while_off(now);
        ((), dropped > 0)
    });
    let due = store.read(|document| document.due(now, &store.on_the_way(DELIVERY_WAIT)));
    let Some(account) = state.event_account_id() else {
        return Due::default();
    };
    let gone: BTreeSet<ReminderKey> = due
        .fire
        .iter()
        .chain(&due.missed)
        .filter(|reminder| matches!(state.webxdc_instance(account, &reminder.instance), Ok(None)))
        .map(Reminder::key)
        .collect();
    if gone.is_empty() {
        return due;
    }
    store.delivered(&gone);
    Due {
        fire: due
            .fire
            .into_iter()
            .filter(|reminder| !gone.contains(&reminder.key()))
            .collect(),
        missed: due
            .missed
            .into_iter()
            .filter(|reminder| !gone.contains(&reminder.key()))
            .collect(),
    }
}

/// The account's reminder scheduler, for as long as its runtime lives.
pub(crate) fn spawn(app: AppHandle, runtime: &Arc<crate::account_host::AccountRuntime>) {
    let state = Arc::clone(runtime.state());
    runtime.spawn("yapp-reminders", async move {
        loop {
            let now = now_ms();
            let due = due_now(&state, now);
            if let Some(event) = DueEvent::of(&due, now) {
                tracing::info!(
                    fired = event.fire.len(),
                    missed = due.missed.len(),
                    "Yapp reminders due"
                );
                deliver(&app, &state, &due, event);
            }
            // Everything due was just offered: what is still due waits for its acknowledgement,
            // so the next look is at the next reminder or after the delivery wait.
            let wait = state
                .yapp_notify()
                .read(super::notify::Document::next_due)
                .map_or(MAX_SLEEP, |next| {
                    let now = now_ms();
                    if next <= now {
                        DELIVERY_WAIT
                    } else {
                        Duration::from_millis(next - now).min(MAX_SLEEP)
                    }
                });
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = state.yapp_notify().changed() => {}
            }
        }
    });
}

/// Hands `due` to whoever shows it. The window acknowledges what it handled; the Android
/// notifier for a paused webview shows them at once, so they go after it ran.
fn deliver(app: &AppHandle, state: &DesktopState, due: &Due, event: DueEvent) {
    #[cfg(target_os = "android")]
    if crate::background_notify::in_background() {
        crate::background_notify::tell_yapp_reminders(state, due);
        let keys: BTreeSet<ReminderKey> = due
            .fire
            .iter()
            .chain(&due.missed)
            .map(Reminder::key)
            .collect();
        state.yapp_notify().delivered(&keys);
        return;
    }
    let keys: BTreeSet<ReminderKey> = event.keys.iter().cloned().collect();
    state.yapp_notify().offered(&keys);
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
        assert_eq!(summary.apps(), ["Events", "Poll", "Checklist"]);
        assert_eq!(summary.groups.len(), 4);
        assert_eq!(summary.groups[0].count, 2);
        assert!(summary.target_text().is_none());
        let one = missed_summary(&[reminder("i1", "Events"), reminder("i1", "Events")]).unwrap();
        assert!(one.target_text().unwrap().contains("\"yapp\":\"i1\""));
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
        assert_eq!(json["fire"][0]["id"], "r");
        assert_eq!(json["fire"][0]["target"]["spaceId"], "aa".repeat(32));
        assert_eq!(json["missed"]["count"], 5);
        assert_eq!(json["missed"]["groups"][0]["target"]["kind"], "channel");
        // Every covered reminder is named for the acknowledgement.
        assert_eq!(json["keys"].as_array().unwrap().len(), 6);
        assert_eq!(json["keys"][0], serde_json::json!(["i1", "r"]));
    }

    #[test]
    fn a_name_posing_as_the_product_is_shown_neutral() {
        for name in [
            "Yappers",
            "yappers",
            "YAPPERS Team",
            "Yapers",
            "Y4ppers",
            "Yаppers",
            "Ｙａｐｐｅｒｓ",
            "Y.a.p.p.e.r.s",
            "Official Yappers",
            "Yáppérs",
            "Yappe\u{301}rs",
            "ⓨⓐⓟⓟⓔⓡⓢ",
            "𝐘𝐚𝐩𝐩𝐞𝐫𝐬",
        ] {
            assert!(poses_as_product(name), "{name}");
            assert_eq!(shown_app_name(name), NEUTRAL_YAPP_NAME);
        }
        for name in ["Events", "Yapp poll", "Happy papers", "Alice"] {
            assert!(!poses_as_product(name), "{name}");
            assert_eq!(shown_app_name(name), name);
        }
    }
}
