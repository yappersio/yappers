//! Yapp permissions and device-local reminders (owner decision 2026-11-29).
//!
//! Pure data and rules, compiled in every build (also the headless server, which has no
//! webview): the store `state.rs` keeps, the scheduler's choices and the missed summary
//! `background_notify` shows. The webview parts (the commands, the bridge API, the scheduler
//! task) live in `webxdc/reminders.rs` and `webxdc/bridge.rs`.
//!
//! A Yapp asks for permissions in `[yappers] permissions` (`archive.rs`); the person answers once
//! per Yapp identity on this device, and the answer is kept here, never synced. The first
//! permission is `notifications`: `webxdc.notifications.schedule({id, at, title, body})` keeps a
//! reminder that this device shows at `at` (Unix ms, UTC), even when the Yapp is closed. Nothing
//! here touches the network, and a Yapp can never notify anyone else's device.
//!
//! The whole state is one sealed settings file per account (`yapp-notifications.json`, ADR 0067):
//! the Yapps switch in Settings, the answers per Yapp identity and the pending reminders.
//!
//! Identity: the grants key on the Yapp's lineage when one is vouched for (a bundled official
//! Yapp, or one this device added from the signed catalog), else on its bundle hash. A manifest
//! never names its own identity (internal notes 3.1): any app could claim
//! a popular app's id and inherit its grants.
//!
//! Firing: [`Document::due`] classifies what is due (removed once delivered). A reminder up to
//! [`ON_TIME_GRACE_MS`] late fires as itself (at most [`MAX_FIRED_PER_INSTANCE`] per Yapp at
//! once); anything later (the device slept, the clock jumped, the app was closed) is folded into
//! one "missed" summary, so a clock jump never fires a burst of stale reminders and nothing stays
//! stuck. While the Settings
//! switch is off, due reminders are dropped, and turning it on again drops what came due meanwhile.
// A headless build (no webview) keeps the store and its rules; only `webxdc` uses the rest.
#![cfg_attr(not(feature = "gui"), allow(dead_code))]

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};

/// A permission a Yapp may ask for in `[yappers] permissions` (one string per id). The set only
/// grows; an id an older host does not know is ignored, never a reason to refuse the Yapp.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum YappPermission {
    /// `webxdc.notifications`: reminders on this device only.
    Notifications,
}

impl YappPermission {
    /// The permission of a manifest id (also the id the UI and the stored grants use, through
    /// serde), or none for an id this build does not know.
    pub(crate) fn from_id(id: &str) -> Option<Self> {
        match id {
            "notifications" => Some(Self::Notifications),
            _ => None,
        }
    }
}

/// Whether `character` may appear in a name or a reminder the host shows: no control
/// characters, no bidirectional marks, embeddings, overrides or isolates.
pub(crate) fn shown_in_a_name(character: char) -> bool {
    !character.is_control() && !is_bidi_format(character)
}

fn is_bidi_format(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// The settings file in the account's data directory.
pub(crate) const FILE: &str = "yapp-notifications.json";

/// The most reminders one Yapp instance keeps waiting.
///
/// bound: live -- pending reminders of one instance; freed when one fires, is cancelled, its
/// instance goes, or the permission is revoked.
pub(crate) const MAX_PENDING_PER_INSTANCE: usize = 64;
/// How far ahead a reminder may be: one year (a leap year included).
///
/// bound: object -- the time window of one reminder; nothing accumulates.
pub(crate) const MAX_AHEAD_MS: u64 = 366 * 24 * 60 * 60 * 1_000;
/// The longest title, in characters.
///
/// bound: object -- the shape of one reminder.
pub(crate) const MAX_TITLE_CHARS: usize = 64;
/// The longest body, in characters.
///
/// bound: object -- the shape of one reminder.
pub(crate) const MAX_BODY_CHARS: usize = 200;
/// The longest reminder id, in characters.
///
/// bound: object -- the shape of one reminder.
pub(crate) const MAX_ID_CHARS: usize = 64;
/// The most reminders of one Yapp that fire as themselves in one pass; the rest join the summary.
///
/// bound: object -- one firing pass; nothing accumulates.
pub(crate) const MAX_FIRED_PER_INSTANCE: usize = 3;
/// The most reminders one account keeps waiting, over all its Yapps.
///
/// bound: live -- pending reminders of the account; freed when one fires, is cancelled, its
/// instance goes, or a permission is revoked. It also bounds the sealed file this module
/// rewrites on each change (about 600 bytes a reminder).
pub(crate) const MAX_PENDING_PER_ACCOUNT: usize = 1_024;
/// The most reminders that fire as themselves in one pass, over every Yapp; the rest join the
/// summary.
///
/// bound: object -- one firing pass; nothing accumulates.
pub(crate) const MAX_FIRED_PER_PASS: usize = 10;
/// How many times an unacknowledged reminder is handed to the window. After that it waits,
/// still pending, until the window acknowledges anything (it is listening again), so a window
/// that never answers is not handed the same reminders every half minute for ever.
///
/// bound: object -- attempts of one reminder; reset by any acknowledgement.
pub(crate) const MAX_OFFERS: u32 = 3;
/// A reminder this late still fires as itself; a later one is "missed".
pub(crate) const ON_TIME_GRACE_MS: u64 = 10 * 60 * 1_000;

/// What the page and the UI are told about one permission of one Yapp.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PermissionState {
    /// Allowed, and the Settings switch is on.
    Granted,
    /// The person said no, or revoked it.
    Denied,
    /// Never answered: the open gate asks.
    Prompt,
    /// The Settings switch "Yapps can send notifications" is off; per-Yapp answers are kept.
    Off,
}

/// The conversation a reminder's tap opens, in the shape `noticeTarget.ts` reads, plus the Yapp
/// instance and its message so the chat can open the Yapp.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum ReminderTarget {
    Direct {
        peer_account_id: String,
        /// The DM message that carries the Yapp.
        message: String,
    },
    /// A group or Space text channel, or a Space app room (`message` is then the pin's bundle
    /// message).
    Channel {
        space_id: String,
        channel_id: String,
        message: String,
    },
}

/// One waiting reminder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reminder {
    /// The Yapp instance, lowercase hex.
    pub(crate) instance: String,
    /// The grant identity (see the module doc).
    pub(crate) identity: String,
    /// The Yapp's own id for the reminder; scheduling the same id again replaces it.
    pub(crate) id: String,
    pub(crate) at_ms: u64,
    pub(crate) title: String,
    pub(crate) body: String,
    /// The Yapp's name as the chat shows it.
    pub(crate) app: String,
    pub(crate) target: ReminderTarget,
}

/// The most app names a missed summary names.
///
/// bound: object -- the shape of one summary.
const MAX_SUMMARY_APPS: usize = 3;
/// The most Yapps a missed summary lists with their conversation; more are only counted.
///
/// bound: object -- the shape of one summary.
const MAX_SUMMARY_GROUPS: usize = 64;
/// One Yapp's part of a missed summary.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MissedGroup {
    pub(crate) instance: String,
    pub(crate) app: String,
    pub(crate) target: ReminderTarget,
    pub(crate) count: usize,
}

/// The one summary of late reminders, by Yapp, so the window can leave out a muted chat's and
/// keep a locked chat's names off the screen.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MissedDto {
    pub(crate) count: usize,
    /// Up to [`MAX_SUMMARY_GROUPS`] Yapps, in the order their reminders were due; the rest are
    /// only in `count`.
    pub(crate) groups: Vec<MissedGroup>,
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

/// One reminder's identity: its instance and the Yapp's own id.
pub(crate) type ReminderKey = (String, String);

impl Reminder {
    pub(crate) fn key(&self) -> ReminderKey {
        (self.instance.clone(), self.id.clone())
    }
}

/// What a page may read back: its own reminders, without the host's bookkeeping.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ListedReminder {
    pub(crate) id: String,
    pub(crate) at: u64,
    pub(crate) title: String,
    pub(crate) body: String,
}

/// One Yapp identity's answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answers {
    granted: BTreeSet<YappPermission>,
    answered: BTreeSet<YappPermission>,
    /// Every bundle hash answered under this identity: a later read whose identity changed
    /// (My Yapps forgot the catalog source, say) still finds the answer by the same bundle.
    #[serde(default)]
    hashes: BTreeSet<String>,
}

fn yes() -> bool {
    true
}

/// The stored document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Document {
    /// Settings: "Yapps can send notifications". On by default.
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    answers: BTreeMap<String, Answers>,
    #[serde(default)]
    pending: Vec<Reminder>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            enabled: true,
            answers: BTreeMap::new(),
            pending: Vec::new(),
        }
    }
}

/// Why a schedule was refused: a polite refuse with a stable code the page reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The Settings switch is off.
    NotificationsOff,
    /// This Yapp has no notifications grant (never asked, denied or revoked), or never declared it.
    NotGranted,
    InvalidId,
    InvalidTime,
    InThePast,
    TooFarAhead,
    InvalidTitle,
    TitleTooLong,
    BodyTooLong,
    /// [`MAX_PENDING_PER_INSTANCE`] reminders already wait for this Yapp, or
    /// [`MAX_PENDING_PER_ACCOUNT`] for the whole account; one must fire or be cancelled first.
    TooMany,
}

impl Refusal {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::NotificationsOff => "notifications_off",
            Self::NotGranted => "not_granted",
            Self::InvalidId => "invalid_id",
            Self::InvalidTime => "invalid_time",
            Self::InThePast => "in_the_past",
            Self::TooFarAhead => "too_far_ahead",
            Self::InvalidTitle => "invalid_title",
            Self::TitleTooLong => "title_too_long",
            Self::BodyTooLong => "body_too_long",
            Self::TooMany => "too_many",
        }
    }
}

/// One schedule request, checked again here whatever the page checked.
#[derive(Clone, Debug)]
pub(crate) struct ScheduleRequest {
    pub(crate) id: String,
    /// Unix ms, UTC, as the page sent it (a JSON number).
    pub(crate) at: f64,
    pub(crate) title: String,
    pub(crate) body: String,
}

/// What one firing pass removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Due {
    /// Shown one by one.
    pub(crate) fire: Vec<Reminder>,
    /// Late ones, shown as one summary at most.
    pub(crate) missed: Vec<Reminder>,
}

/// A reminder id: printable, no controls, within its bound.
fn valid_id(id: &str) -> bool {
    let count = id.chars().count();
    (1..=MAX_ID_CHARS).contains(&count) && !id.chars().any(char::is_control)
}

/// Notification text as the system shows it: controls and bidirectional overrides dropped,
/// trimmed. `None` when it is longer than `max` characters.
fn clean_text(text: &str, max: usize) -> Option<String> {
    let cleaned: String = text
        .chars()
        .filter(|character| shown_in_a_name(*character))
        .collect();
    let cleaned = cleaned.trim().to_owned();
    (cleaned.chars().count() <= max).then_some(cleaned)
}

impl Document {
    pub(crate) const fn enabled(&self) -> bool {
        self.enabled
    }

    /// The answers key of a Yapp: its identity when answered under it, else the identity an
    /// earlier answer of the same bundle was kept under.
    fn key_for(&self, identity: &str, hash: &str) -> String {
        if self.answers.contains_key(identity) {
            return identity.to_owned();
        }
        self.answers
            .iter()
            .find(|(_, answers)| answers.hashes.contains(hash))
            .map_or_else(|| identity.to_owned(), |(key, _)| key.clone())
    }

    /// Every answers key that names this Yapp: its identity and any key holding its bundle.
    fn linked_keys(&self, identity: &str, hash: &str) -> BTreeSet<String> {
        let mut keys: BTreeSet<String> = self
            .answers
            .iter()
            .filter(|(_, answers)| answers.hashes.contains(hash))
            .map(|(key, _)| key.clone())
            .collect();
        keys.insert(identity.to_owned());
        keys
    }

    /// The state `permission` has for the Yapp (`identity`, bundle `hash`) now.
    pub(crate) fn state(
        &self,
        identity: &str,
        hash: &str,
        permission: YappPermission,
    ) -> PermissionState {
        let answers = self.answers.get(&self.key_for(identity, hash));
        if permission == YappPermission::Notifications && !self.enabled {
            return PermissionState::Off;
        }
        match answers {
            Some(answers) if answers.granted.contains(&permission) => PermissionState::Granted,
            Some(answers) if answers.answered.contains(&permission) => PermissionState::Denied,
            _ => PermissionState::Prompt,
        }
    }

    /// Records the person's answer under the Yapp's identity, remembering its bundle. A no (or a
    /// revoke) applies to every key that names the same Yapp and deletes their pending
    /// reminders; answers how many went.
    pub(crate) fn answer(
        &mut self,
        identity: &str,
        hash: &str,
        permission: YappPermission,
        allow: bool,
    ) -> usize {
        let linked = self.linked_keys(identity, hash);
        let answers = self.answers.entry(identity.to_owned()).or_default();
        answers.answered.insert(permission);
        answers.hashes.insert(hash.to_owned());
        if allow {
            answers.granted.insert(permission);
            return 0;
        }
        for key in &linked {
            if let Some(answers) = self.answers.get_mut(key) {
                answers.granted.remove(&permission);
                answers.answered.insert(permission);
            }
        }
        if permission != YappPermission::Notifications {
            return 0;
        }
        let before = self.pending.len();
        self.pending
            .retain(|reminder| !linked.contains(&reminder.identity));
        before - self.pending.len()
    }

    /// The Settings switch. Turning it on drops every reminder that came due while it was off:
    /// they are never fired late as a burst.
    pub(crate) fn set_enabled(&mut self, enabled: bool, now_ms: u64) {
        if enabled && !self.enabled {
            self.pending.retain(|reminder| reminder.at_ms > now_ms);
        }
        self.enabled = enabled;
    }

    /// Keeps one reminder for `instance`; the same id again replaces the old one.
    #[allow(
        clippy::too_many_arguments,
        reason = "one reminder and the facts of its Yapp"
    )]
    pub(crate) fn schedule(
        &mut self,
        request: ScheduleRequest,
        instance: &str,
        identity: &str,
        hash: &str,
        app: &str,
        target: &ReminderTarget,
        now_ms: u64,
    ) -> Result<(), Refusal> {
        match self.state(identity, hash, YappPermission::Notifications) {
            PermissionState::Granted => {}
            PermissionState::Off => return Err(Refusal::NotificationsOff),
            PermissionState::Denied | PermissionState::Prompt => return Err(Refusal::NotGranted),
        }
        if !valid_id(&request.id) {
            return Err(Refusal::InvalidId);
        }
        // A JSON number: whole, finite, positive milliseconds.
        if !request.at.is_finite() || request.at.fract() != 0.0 || request.at < 0.0 {
            return Err(Refusal::InvalidTime);
        }
        if request.at > 9_007_199_254_740_991.0 {
            return Err(Refusal::TooFarAhead);
        }
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked whole, positive and within the safe integer range above"
        )]
        let at_ms = request.at as u64;
        if at_ms <= now_ms {
            return Err(Refusal::InThePast);
        }
        if at_ms - now_ms > MAX_AHEAD_MS {
            return Err(Refusal::TooFarAhead);
        }
        let title = clean_text(&request.title, MAX_TITLE_CHARS).ok_or(Refusal::TitleTooLong)?;
        if title.is_empty() {
            return Err(Refusal::InvalidTitle);
        }
        let body = clean_text(&request.body, MAX_BODY_CHARS).ok_or(Refusal::BodyTooLong)?;
        let replaced = self
            .pending
            .iter()
            .position(|reminder| reminder.instance == instance && reminder.id == request.id);
        if replaced.is_none()
            && (self.pending.len() >= MAX_PENDING_PER_ACCOUNT
                || self
                    .pending
                    .iter()
                    .filter(|reminder| reminder.instance == instance)
                    .count()
                    >= MAX_PENDING_PER_INSTANCE)
        {
            return Err(Refusal::TooMany);
        }
        let reminder = Reminder {
            instance: instance.to_owned(),
            identity: self.key_for(identity, hash),
            id: request.id,
            at_ms,
            title,
            body,
            app: app.to_owned(),
            target: target.clone(),
        };
        match replaced {
            Some(index) => self.pending[index] = reminder,
            None => self.pending.push(reminder),
        }
        Ok(())
    }

    /// Removes `instance`'s reminder `id`; answers whether it was there.
    pub(crate) fn cancel(&mut self, instance: &str, id: &str) -> bool {
        let before = self.pending.len();
        self.pending
            .retain(|reminder| !(reminder.instance == instance && reminder.id == id));
        before != self.pending.len()
    }

    /// `instance`'s reminders, soonest first.
    pub(crate) fn list(&self, instance: &str) -> Vec<ListedReminder> {
        let mut listed: Vec<_> = self
            .pending
            .iter()
            .filter(|reminder| reminder.instance == instance)
            .map(|reminder| ListedReminder {
                id: reminder.id.clone(),
                at: reminder.at_ms,
                title: reminder.title.clone(),
                body: reminder.body.clone(),
            })
            .collect();
        listed.sort_by(|left, right| left.at.cmp(&right.at).then(left.id.cmp(&right.id)));
        listed
    }

    /// Forgets every reminder of `instance` (its message or app room is gone).
    pub(crate) fn forget_instance(&mut self, instance: &str) -> usize {
        let before = self.pending.len();
        self.pending
            .retain(|reminder| reminder.instance != instance);
        before - self.pending.len()
    }

    /// When the next reminder is due, if any waits.
    pub(crate) fn next_due(&self) -> Option<u64> {
        self.pending.iter().map(|reminder| reminder.at_ms).min()
    }

    /// With the switch off, what is due is dropped: it never fires, now or later. Answers how
    /// many went.
    pub(crate) fn drop_due_while_off(&mut self, now_ms: u64) -> usize {
        if self.enabled {
            return 0;
        }
        let before = self.pending.len();
        self.pending.retain(|reminder| reminder.at_ms > now_ms);
        before - self.pending.len()
    }

    /// What is due at `now_ms`, classified (see the module doc), without removing anything:
    /// the caller removes a reminder once it was delivered ([`Self::remove`]). `skip` names
    /// reminders already on their way.
    pub(crate) fn due(&self, now_ms: u64, skip: &BTreeSet<ReminderKey>) -> Due {
        if !self.enabled {
            return Due::default();
        }
        let mut due: Vec<&Reminder> = self
            .pending
            .iter()
            .filter(|reminder| reminder.at_ms <= now_ms && !skip.contains(&reminder.key()))
            .collect();
        due.sort_by(|left, right| left.at_ms.cmp(&right.at_ms).then(left.id.cmp(&right.id)));
        let mut fired_per_instance: BTreeMap<&str, usize> = BTreeMap::new();
        let mut result = Due::default();
        for reminder in due {
            let fired = fired_per_instance
                .entry(reminder.instance.as_str())
                .or_default();
            if now_ms - reminder.at_ms <= ON_TIME_GRACE_MS
                && *fired < MAX_FIRED_PER_INSTANCE
                && result.fire.len() < MAX_FIRED_PER_PASS
            {
                *fired += 1;
                result.fire.push(reminder.clone());
            } else {
                result.missed.push(reminder.clone());
            }
        }
        result
    }

    /// Removes the reminders `keys` names (delivered); answers how many went.
    pub(crate) fn remove(&mut self, keys: &BTreeSet<ReminderKey>) -> usize {
        let before = self.pending.len();
        self.pending
            .retain(|reminder| !keys.contains(&reminder.key()));
        before - self.pending.len()
    }

    /// Classifies and removes in one step, as a delivery that cannot fail.
    #[cfg(test)]
    pub(crate) fn take_due(&mut self, now_ms: u64) -> Due {
        self.drop_due_while_off(now_ms);
        let due = self.due(now_ms, &BTreeSet::new());
        let keys: BTreeSet<ReminderKey> = due
            .fire
            .iter()
            .chain(&due.missed)
            .map(Reminder::key)
            .collect();
        self.remove(&keys);
        due
    }

    /// The instances that have reminders waiting.
    #[cfg(test)]
    pub(crate) fn instances(&self) -> BTreeSet<String> {
        self.pending
            .iter()
            .map(|reminder| reminder.instance.clone())
            .collect()
    }
}

/// One account's file, held in memory and written whole on every change.
pub(crate) struct YappNotifyStore {
    /// `None` in tests: nothing is written.
    path: Option<PathBuf>,
    document: std::sync::Mutex<Document>,
    /// Wakes the scheduler when the next due time may have moved.
    changed: tokio::sync::Notify,
    /// Reminders handed to the window and not acknowledged yet, with when they were handed.
    /// Each with when it was last handed and how many times; see [`MAX_OFFERS`].
    on_the_way: std::sync::Mutex<BTreeMap<ReminderKey, (std::time::Instant, u32)>>,
}

impl YappNotifyStore {
    /// Reads the file; a missing or unreadable one is a fresh document (the app always starts,
    /// and an unreadable file costs only the waiting reminders and the answers).
    pub(crate) fn open(path: PathBuf) -> Self {
        let document =
            match crate::state::settings_file::read_sealed_settings_file::<Document>(&path) {
                Ok(document) => document.unwrap_or_default(),
                Err(error) => {
                    tracing::warn!(%error, "Yapp notifications unreadable, starting fresh");
                    Document::default()
                }
            };
        Self {
            path: Some(path),
            document: std::sync::Mutex::new(document),
            changed: tokio::sync::Notify::new(),
            on_the_way: std::sync::Mutex::new(BTreeMap::new()),
        }
    }

    #[cfg(test)]
    pub(crate) fn in_memory(document: Document) -> Self {
        Self {
            path: None,
            document: std::sync::Mutex::new(document),
            changed: tokio::sync::Notify::new(),
            on_the_way: std::sync::Mutex::new(BTreeMap::new()),
        }
    }

    /// Reads the document.
    pub(crate) fn read<T>(&self, read: impl FnOnce(&Document) -> T) -> T {
        read(&self.document.lock_unpoisoned())
    }

    /// Changes the document and writes it when `change` says it changed something. A failed
    /// write keeps the change in memory and logs it; the next change writes again.
    pub(crate) fn change<T>(&self, change: impl FnOnce(&mut Document) -> (T, bool)) -> T {
        let mut document = self.document.lock_unpoisoned();
        let (answer, changed) = change(&mut document);
        if changed {
            if let Some(path) = &self.path
                && let Err(error) =
                    crate::state::settings_file::write_sealed_settings_file(path, &*document)
            {
                tracing::warn!(%error, "Yapp notifications were not saved");
            }
            drop(document);
            self.changed.notify_one();
        }
        answer
    }

    /// The reminders not to hand to the window now: handed less than `wait` ago, or already
    /// handed [`MAX_OFFERS`] times with no acknowledgement since. A reminder whose wait is over
    /// is offered again (by then late: in the missed summary).
    pub(crate) fn on_the_way(&self, wait: std::time::Duration) -> BTreeSet<ReminderKey> {
        let mut on_the_way = self.on_the_way.lock_unpoisoned();
        on_the_way.retain(|_, (handed, offers)| *offers >= MAX_OFFERS || handed.elapsed() < wait);
        on_the_way.keys().cloned().collect()
    }

    /// `keys` were handed to the window.
    pub(crate) fn offered(&self, keys: &BTreeSet<ReminderKey>) {
        let now = std::time::Instant::now();
        let mut on_the_way = self.on_the_way.lock_unpoisoned();
        for key in keys {
            let entry = on_the_way.entry(key.clone()).or_insert((now, 0));
            *entry = (now, entry.1 + 1);
        }
    }

    /// `keys` were shown (or handled by the notification rules): they go for good. Any
    /// acknowledgement means a window listens again: reminders held back after their last offer
    /// are offered once more.
    pub(crate) fn delivered(&self, keys: &BTreeSet<ReminderKey>) {
        {
            let mut on_the_way = self.on_the_way.lock_unpoisoned();
            for key in keys {
                on_the_way.remove(key);
            }
            on_the_way.retain(|_, (_, offers)| *offers < MAX_OFFERS);
        }
        self.change(|document| {
            let removed = document.remove(keys);
            ((), removed > 0)
        });
    }

    /// Resolves when a change may have moved the next due time.
    pub(crate) async fn changed(&self) {
        self.changed.notified().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000_000;
    const MINUTE: u64 = 60_000;

    fn target() -> ReminderTarget {
        ReminderTarget::Direct {
            peer_account_id: "ab".repeat(32),
            message: "cd".repeat(32),
        }
    }

    /// The tests' bundle hash of an identity: `hash:a` is bundle `ha`.
    fn hash_of(identity: &str) -> String {
        identity.replace("hash:", "h")
    }

    fn granted(identity: &str) -> Document {
        let mut document = Document::default();
        document.answer(
            identity,
            &hash_of(identity),
            YappPermission::Notifications,
            true,
        );
        document
    }

    fn request(id: &str, at: u64) -> ScheduleRequest {
        #[allow(clippy::cast_precision_loss, reason = "test times are far below 2^53")]
        let at = at as f64;
        ScheduleRequest {
            id: id.to_owned(),
            at,
            title: "Board games".to_owned(),
            body: "Sat 17:00 at Moda".to_owned(),
        }
    }

    fn schedule(document: &mut Document, instance: &str, id: &str, at: u64) -> Result<(), Refusal> {
        document.schedule(
            request(id, at),
            instance,
            "hash:a",
            "ha",
            "Events",
            &target(),
            NOW,
        )
    }

    #[test]
    fn a_new_document_is_on_and_asks() {
        let document = Document::default();
        assert!(document.enabled());
        assert_eq!(
            document.state("hash:a", "ha", YappPermission::Notifications),
            PermissionState::Prompt
        );
        // The stored shape reads back, and an empty object is the default (switch on).
        let read: Document = serde_json::from_str("{}").unwrap();
        assert_eq!(read, Document::default());
    }

    #[test]
    fn grant_deny_and_revoke_are_per_identity_and_revoke_clears_pending() {
        let mut document = granted("hash:a");
        document.answer("hash:b", "hb", YappPermission::Notifications, true);
        assert_eq!(
            document.state("hash:a", "ha", YappPermission::Notifications),
            PermissionState::Granted
        );
        schedule(&mut document, "i1", "r1", NOW + MINUTE).unwrap();
        schedule(&mut document, "i2", "r1", NOW + MINUTE).unwrap();
        document
            .schedule(
                request("r1", NOW + MINUTE),
                "i3",
                "hash:b",
                "hb",
                "Poll",
                &target(),
                NOW,
            )
            .unwrap();
        // Revoking hash:a removes its two reminders and leaves hash:b's.
        assert_eq!(
            document.answer("hash:a", "ha", YappPermission::Notifications, false),
            2
        );
        assert_eq!(
            document.state("hash:a", "ha", YappPermission::Notifications),
            PermissionState::Denied
        );
        assert_eq!(document.instances(), BTreeSet::from(["i3".to_owned()]));
        assert_eq!(
            schedule(&mut document, "i1", "r2", NOW + MINUTE),
            Err(Refusal::NotGranted)
        );
        // Never asked is not granted either.
        assert_eq!(
            Document::default().schedule(
                request("r", NOW + MINUTE),
                "i",
                "hash:z",
                "hz",
                "X",
                &target(),
                NOW
            ),
            Err(Refusal::NotGranted)
        );
    }

    #[test]
    fn every_bound_refuses_politely_with_its_code() {
        let mut document = granted("hash:a");
        let refused = |document: &mut Document, request: ScheduleRequest| {
            document.schedule(request, "i1", "hash:a", "ha", "Events", &target(), NOW)
        };
        assert_eq!(
            refused(&mut document, request("r", NOW)),
            Err(Refusal::InThePast)
        );
        assert_eq!(
            refused(&mut document, request("r", NOW - 1)),
            Err(Refusal::InThePast)
        );
        assert_eq!(
            refused(&mut document, request("r", NOW + MAX_AHEAD_MS + 1)),
            Err(Refusal::TooFarAhead)
        );
        assert_eq!(
            refused(&mut document, request("r", NOW + MAX_AHEAD_MS)),
            Ok(())
        );
        let mut fractional = request("r", NOW + MINUTE);
        fractional.at += 0.5;
        assert_eq!(
            refused(&mut document, fractional),
            Err(Refusal::InvalidTime)
        );
        let mut nan = request("r", NOW + MINUTE);
        nan.at = f64::NAN;
        assert_eq!(refused(&mut document, nan), Err(Refusal::InvalidTime));
        assert_eq!(
            refused(&mut document, request("", NOW + MINUTE)),
            Err(Refusal::InvalidId)
        );
        assert_eq!(
            refused(
                &mut document,
                request(&"x".repeat(MAX_ID_CHARS + 1), NOW + MINUTE)
            ),
            Err(Refusal::InvalidId)
        );
        assert_eq!(
            refused(&mut document, request("a\nb", NOW + MINUTE)),
            Err(Refusal::InvalidId)
        );
        let mut long_title = request("r", NOW + MINUTE);
        long_title.title = "t".repeat(MAX_TITLE_CHARS + 1);
        assert_eq!(
            refused(&mut document, long_title),
            Err(Refusal::TitleTooLong)
        );
        let mut exact_title = request("r", NOW + MINUTE);
        exact_title.title = "ü".repeat(MAX_TITLE_CHARS);
        assert_eq!(refused(&mut document, exact_title), Ok(()));
        let mut empty_title = request("r", NOW + MINUTE);
        empty_title.title = " \u{202E} ".to_owned();
        assert_eq!(
            refused(&mut document, empty_title),
            Err(Refusal::InvalidTitle)
        );
        let mut long_body = request("r", NOW + MINUTE);
        long_body.body = "b".repeat(MAX_BODY_CHARS + 1);
        assert_eq!(refused(&mut document, long_body), Err(Refusal::BodyTooLong));
    }

    #[test]
    fn sixty_four_wait_per_instance_and_the_same_id_replaces() {
        let mut document = granted("hash:a");
        for index in 0..MAX_PENDING_PER_INSTANCE {
            schedule(&mut document, "i1", &format!("r{index}"), NOW + MINUTE).unwrap();
        }
        assert_eq!(
            schedule(&mut document, "i1", "one-more", NOW + MINUTE),
            Err(Refusal::TooMany)
        );
        // Replacing an existing id is not a new one; another instance has its own room.
        schedule(&mut document, "i1", "r0", NOW + 2 * MINUTE).unwrap();
        schedule(&mut document, "i2", "r0", NOW + MINUTE).unwrap();
        assert_eq!(document.list("i1").len(), MAX_PENDING_PER_INSTANCE);
        assert_eq!(document.list("i1").last().unwrap().id, "r0");
        // A cancel frees a slot.
        assert!(document.cancel("i1", "r5"));
        assert!(!document.cancel("i1", "r5"));
        schedule(&mut document, "i1", "one-more", NOW + MINUTE).unwrap();
        // Twice the bound over time: firing frees every slot, so the bound never fills for life.
        let due = document.take_due(NOW + 2 * MINUTE);
        assert_eq!(
            due.fire.len() + due.missed.len(),
            MAX_PENDING_PER_INSTANCE + 1
        );
        for index in 0..MAX_PENDING_PER_INSTANCE {
            document
                .schedule(
                    request(&format!("again{index}"), NOW + 3 * MINUTE),
                    "i1",
                    "hash:a",
                    "ha",
                    "Events",
                    &target(),
                    NOW + 2 * MINUTE,
                )
                .unwrap();
        }
    }

    #[test]
    fn a_due_reminder_fires_once_and_a_cancelled_one_never() {
        let mut document = granted("hash:a");
        schedule(&mut document, "i1", "soon", NOW + MINUTE).unwrap();
        schedule(&mut document, "i1", "cancelled", NOW + MINUTE).unwrap();
        schedule(&mut document, "i1", "later", NOW + 5 * MINUTE).unwrap();
        assert!(document.cancel("i1", "cancelled"));
        assert_eq!(document.next_due(), Some(NOW + MINUTE));
        assert_eq!(document.take_due(NOW + MINUTE - 1), Due::default());
        let due = document.take_due(NOW + MINUTE);
        assert_eq!(
            due.fire
                .iter()
                .map(|reminder| reminder.id.as_str())
                .collect::<Vec<_>>(),
            ["soon"]
        );
        assert!(due.missed.is_empty());
        assert_eq!(document.take_due(NOW + MINUTE), Due::default());
        assert_eq!(document.next_due(), Some(NOW + 5 * MINUTE));
    }

    #[test]
    fn a_clock_jump_fires_no_burst_only_one_missed_summary() {
        let mut document = granted("hash:a");
        for hour in 1..=40 {
            schedule(
                &mut document,
                "i1",
                &format!("h{hour}"),
                NOW + hour * 60 * MINUTE,
            )
            .unwrap();
        }
        // The clock jumps two days ahead: everything is stale, nothing fires as itself.
        let due = document.take_due(NOW + 48 * 60 * MINUTE);
        assert!(due.fire.is_empty());
        assert_eq!(due.missed.len(), 40);
        // Nothing is left to fire again, and nothing is stuck.
        assert_eq!(document.next_due(), None);
        // A clock that jumps back never fires early.
        schedule(&mut document, "i1", "back", NOW + 10 * MINUTE).unwrap();
        assert_eq!(document.take_due(NOW - 60 * MINUTE), Due::default());
        assert_eq!(document.next_due(), Some(NOW + 10 * MINUTE));
    }

    #[test]
    fn on_time_reminders_of_one_yapp_fire_at_most_three_at_once() {
        let mut document = granted("hash:a");
        for index in 0..10 {
            schedule(&mut document, "i1", &format!("r{index}"), NOW + MINUTE).unwrap();
        }
        schedule(&mut document, "i2", "other", NOW + MINUTE).unwrap();
        let due = document.take_due(NOW + MINUTE + ON_TIME_GRACE_MS);
        assert_eq!(
            due.fire
                .iter()
                .filter(|reminder| reminder.instance == "i1")
                .count(),
            3
        );
        assert_eq!(
            due.fire
                .iter()
                .filter(|reminder| reminder.instance == "i2")
                .count(),
            1
        );
        assert_eq!(due.missed.len(), 7);
    }

    #[test]
    fn the_settings_switch_suppresses_and_drops_what_came_due_while_off() {
        let mut document = granted("hash:a");
        schedule(&mut document, "i1", "while-off", NOW + MINUTE).unwrap();
        schedule(&mut document, "i1", "after", NOW + 60 * MINUTE).unwrap();
        document.set_enabled(false, NOW);
        // Grants are kept but the state reads off, and new schedules are refused.
        assert_eq!(
            document.state("hash:a", "ha", YappPermission::Notifications),
            PermissionState::Off
        );
        assert_eq!(
            schedule(&mut document, "i1", "new", NOW + MINUTE),
            Err(Refusal::NotificationsOff)
        );
        // A due reminder is dropped silently while off.
        assert_eq!(document.take_due(NOW + 2 * MINUTE), Due::default());
        assert_eq!(document.list("i1").len(), 1);
        // Back on: the grant is still there, and nothing due meanwhile fires late.
        document.set_enabled(false, NOW + 3 * MINUTE);
        schedule_raw_due(&mut document, NOW + 4 * MINUTE);
        document.set_enabled(true, NOW + 5 * MINUTE);
        assert_eq!(
            document.state("hash:a", "ha", YappPermission::Notifications),
            PermissionState::Granted
        );
        assert_eq!(
            document
                .list("i1")
                .iter()
                .map(|listed| listed.id.as_str())
                .collect::<Vec<_>>(),
            ["after"]
        );
        let due = document.take_due(NOW + 60 * MINUTE);
        assert_eq!(due.fire.len(), 1);
        // Per-Yapp revoke still works while the switch is off.
        let mut document = granted("hash:a");
        schedule(&mut document, "i1", "r", NOW + MINUTE).unwrap();
        document.set_enabled(false, NOW);
        assert_eq!(
            document.answer("hash:a", "ha", YappPermission::Notifications, false),
            1
        );
        document.set_enabled(true, NOW);
        assert_eq!(
            document.state("hash:a", "ha", YappPermission::Notifications),
            PermissionState::Denied
        );
    }

    /// A reminder already in the file that came due while the switch was off.
    fn schedule_raw_due(document: &mut Document, at_ms: u64) {
        document.pending.push(Reminder {
            instance: "i1".to_owned(),
            identity: "hash:a".to_owned(),
            id: "came-due-while-off".to_owned(),
            at_ms,
            title: "t".to_owned(),
            body: String::new(),
            app: "Events".to_owned(),
            target: target(),
        });
    }

    #[test]
    fn forgetting_an_instance_removes_its_reminders() {
        let mut document = granted("hash:a");
        schedule(&mut document, "i1", "r", NOW + MINUTE).unwrap();
        schedule(&mut document, "i2", "r", NOW + MINUTE).unwrap();
        assert_eq!(document.forget_instance("i1"), 1);
        assert_eq!(document.instances(), BTreeSet::from(["i2".to_owned()]));
    }

    #[test]
    fn the_store_writes_only_on_change_and_wakes_the_scheduler() {
        let store = YappNotifyStore::in_memory(granted("hash:a"));
        // An offered reminder is not offered again until its wait is over, and goes once delivered.
        let key = ("i9".to_owned(), "r".to_owned());
        store.offered(&BTreeSet::from([key.clone()]));
        assert!(
            store
                .on_the_way(std::time::Duration::from_secs(30))
                .contains(&key)
        );
        assert!(store.on_the_way(std::time::Duration::ZERO).is_empty());
        // A window that never acknowledges is handed a reminder three times, then no more until
        // it acknowledges anything.
        for _ in 0..MAX_OFFERS {
            store.offered(&BTreeSet::from([key.clone()]));
        }
        assert!(store.on_the_way(std::time::Duration::ZERO).contains(&key));
        store.delivered(&BTreeSet::from([("other".to_owned(), "r".to_owned())]));
        assert!(store.on_the_way(std::time::Duration::ZERO).is_empty());
        let answer = store.change(|document| {
            let scheduled = document.schedule(
                request("r", NOW + MINUTE),
                "i1",
                "hash:a",
                "ha",
                "Events",
                &target(),
                NOW,
            );
            let changed = scheduled.is_ok();
            (scheduled, changed)
        });
        assert_eq!(answer, Ok(()));
        assert_eq!(store.read(Document::next_due), Some(NOW + MINUTE));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        // The change above stored a wake-up permit: the scheduler sees it at once.
        runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(1), store.changed())
                .await
                .expect("a change wakes the scheduler");
        });
    }

    #[test]
    fn a_grant_follows_the_bundle_when_its_identity_changes_and_a_revoke_reaches_every_key() {
        // Granted while My Yapps knew the catalog source.
        let mut document = Document::default();
        document.answer("catalog:events", "hE", YappPermission::Notifications, true);
        // The source is forgotten: the same bundle now reads as `hash:E`, and keeps its grant.
        assert_eq!(
            document.state("hash:E", "hE", YappPermission::Notifications),
            PermissionState::Granted
        );
        document
            .schedule(
                request("r", NOW + MINUTE),
                "i1",
                "hash:E",
                "hE",
                "Events",
                &target(),
                NOW,
            )
            .unwrap();
        assert_eq!(document.pending[0].identity, "catalog:events");
        // A revoke under the new identity removes the reminder kept under the old one.
        assert_eq!(
            document.answer("hash:E", "hE", YappPermission::Notifications, false),
            1
        );
        assert_eq!(
            document.state("catalog:events", "hE", YappPermission::Notifications),
            PermissionState::Denied
        );
        // Another bundle never inherits it.
        assert_eq!(
            document.state("hash:F", "hF", YappPermission::Notifications),
            PermissionState::Prompt
        );
    }

    #[test]
    fn one_account_keeps_at_most_1024_reminders() {
        let mut document = granted("hash:a");
        for index in 0..MAX_PENDING_PER_ACCOUNT {
            let instance = format!("i{}", index / MAX_PENDING_PER_INSTANCE);
            schedule(&mut document, &instance, &format!("r{index}"), NOW + MINUTE).unwrap();
        }
        assert_eq!(
            schedule(&mut document, "fresh-instance", "r", NOW + MINUTE),
            Err(Refusal::TooMany)
        );
        // Replacing one still works, and a fired one frees a slot.
        schedule(&mut document, "i0", "r0", NOW + 2 * MINUTE).unwrap();
        assert!(document.cancel("i0", "r1"));
        schedule(&mut document, "fresh-instance", "r", NOW + MINUTE).unwrap();
    }

    #[test]
    fn one_pass_fires_at_most_ten_over_every_yapp() {
        let mut document = granted("hash:a");
        for index in 0..30 {
            schedule(&mut document, &format!("i{index}"), "r", NOW + MINUTE).unwrap();
        }
        let due = document.take_due(NOW + MINUTE);
        assert_eq!(due.fire.len(), MAX_FIRED_PER_PASS);
        assert_eq!(due.missed.len(), 20);
    }

    #[test]
    fn due_reminders_stay_until_delivered() {
        let mut document = granted("hash:a");
        schedule(&mut document, "i1", "r", NOW + MINUTE).unwrap();
        let due = document.due(NOW + MINUTE, &BTreeSet::new());
        assert_eq!(due.fire.len(), 1);
        // Not delivered yet: still there, and the next pass finds it again unless it is on its way.
        assert_eq!(document.list("i1").len(), 1);
        let on_the_way = BTreeSet::from([due.fire[0].key()]);
        assert_eq!(document.due(NOW + MINUTE, &on_the_way), Due::default());
        assert_eq!(document.remove(&on_the_way), 1);
        assert!(document.list("i1").is_empty());
    }
}
