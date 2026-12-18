//! Online presence and typing on the desktop (plan slices S44f and S45c, ADR
//! 0055 owner decisions 77 to 83; see `hub_app`'s `space_presence` and
//! `typing` modules).
//!
//! ## The settings
//!
//! `presence-settings.json` in the data directory holds this device's two
//! settings, `{ "shareStatus": bool, "typingIndicators": bool }`, and, while
//! sharing is off, `"hiddenSinceMs"`: when it was turned off, the creation
//! time of the hidden states that keep telling peers so. It is written
//! durably (`settings_file.rs`). A missing file is both on; a file that does
//! not read or parse is logged and fails closed, both off, hidden from the
//! time the app opens; a stored time later than the open becomes the open's,
//! and is kept. A change whose write fails still turns off, for this run,
//! what it turns off, and reports the failure. Both apply to this device only: sharing off hides it
//! from peers without a last seen, and typing indicators off neither send
//! nor show typing. They apply to the app as the state opens and at every
//! change.
//!
//! ## Presence and typing
//!
//! `scoped_space_presence` lists every member of a Space with whether it is
//! online, its last seen and -- only for an online member this device holds
//! a live session with -- the session's path and round-trip time, read now;
//! the `spacePresence` invalidation follows its changes at most once a
//! second. Asked for a voice channel, it lists only the people in it now,
//! for a call's screens: its work and answer grow with the call, not the
//! Space, and it reads outside the operations lock. `scoped_set_typing`
//! sends this device's typing signal, signed by the key its running network
//! uses, so it never unlocks the device, and without waiting for the
//! operations lock, so a repeat is never late. The `scoped-typing-changed`
//! event (`typing_events.rs`) carries each change of who types in a channel,
//! and `scoped_channel_typers` who types there now, for a view shown after
//! the channel's last event.

use hub_core::sync::LockExt;
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, atomic::Ordering},
};

use hub_app::{ScopedMemberPresence, ScopedPeerLink, ScopedTypingChange};
use hub_core::limits::MAX_JS_SAFE_INTEGER;
use hub_net::HubTransportPath;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::latency_trace::CommandTrace;

use super::scoped_spaces::{
    map_scoped_projection_error, map_scoped_room_error, parse_scoped_channel_id,
    parse_scoped_room_id,
};
use super::settings_file::{read_settings_file, write_settings_file};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

/// Where the settings persist, in the data directory.
const PRESENCE_SETTINGS_FILE: &str = "presence-settings.json";

/// This device's presence and typing settings, as `get_presence_settings`
/// and `set_presence_settings` carry them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresenceSettings {
    /// Whether this device shares its online status and last seen.
    pub share_status: bool,
    /// Whether this device sends and shows typing.
    pub typing_indicators: bool,
}

impl Default for PresenceSettings {
    fn default() -> Self {
        Self {
            share_status: true,
            typing_indicators: true,
        }
    }
}

/// The settings as `presence-settings.json` holds them (see the module
/// doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredPresenceSettings {
    share_status: bool,
    typing_indicators: bool,
    /// When sharing was turned off, while it is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hidden_since_ms: Option<u64>,
}

impl StoredPresenceSettings {
    /// What a missing file gives: both on.
    const DEFAULT: Self = Self {
        share_status: true,
        typing_indicators: true,
        hidden_since_ms: None,
    };

    /// What a file that does not read or parse gives: both off.
    const CLOSED: Self = Self {
        share_status: false,
        typing_indicators: false,
        hidden_since_ms: None,
    };

    /// `settings`, sharing off hiding since `hidden_since_ms` when it names
    /// a time, else since `now_ms`; sharing on hides since nothing.
    fn of(settings: PresenceSettings, hidden_since_ms: Option<u64>, now_ms: u64) -> Self {
        let hidden_since_ms = hidden_since_ms.unwrap_or(now_ms);
        Self {
            share_status: settings.share_status,
            typing_indicators: settings.typing_indicators,
            hidden_since_ms: (!settings.share_status).then_some(hidden_since_ms),
        }
    }

    const fn settings(self) -> PresenceSettings {
        PresenceSettings {
            share_status: self.share_status,
            typing_indicators: self.typing_indicators,
        }
    }
}

/// This device's settings (see the module doc), held by [`DesktopState`].
pub(super) struct DesktopPresenceSettings {
    path: PathBuf,
    stored: Mutex<StoredPresenceSettings>,
}

impl DesktopPresenceSettings {
    /// The settings read back from `data_dir` (see the module doc).
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(PRESENCE_SETTINGS_FILE);
        let read = match read_settings_file::<StoredPresenceSettings>(&path) {
            Ok(stored) => stored.unwrap_or(StoredPresenceSettings::DEFAULT),
            Err(error) => {
                eprintln!(
                    "Hub desktop presence settings unreadable, sharing and typing indicators \
                     off: {error}"
                );
                StoredPresenceSettings::CLOSED
            }
        };
        // Sharing off without its time hides from now; a clock before 1970,
        // from then. A time later than now -- the clock ran ahead when
        // sharing was turned off -- is now, kept from here on, so peers never
        // refuse the hidden states as too far ahead.
        let opened_ms = now_ms();
        let hidden_since_ms = read.hidden_since_ms.map(|since| since.min(opened_ms));
        let stored = StoredPresenceSettings::of(read.settings(), hidden_since_ms, opened_ms);
        if hidden_since_ms != read.hidden_since_ms
            && let Err(error) = write_settings_file(&path, &stored)
        {
            eprintln!("Hub desktop presence settings were not saved at the open: {error}");
        }
        Self {
            path,
            stored: Mutex::new(stored),
        }
    }

    fn stored(&self) -> StoredPresenceSettings {
        *self.stored.lock_unpoisoned()
    }

    pub(super) fn current(&self) -> PresenceSettings {
        self.stored().settings()
    }

    /// Since when this device hides its status, while sharing is off.
    pub(super) fn hidden_since_ms(&self) -> Option<u64> {
        self.stored().hidden_since_ms
    }

    /// Imports a salvaged file through this owner's typed reader and save
    /// path; whether it did.
    pub(super) fn import_salvaged(&self, from: &Path, now_ms: u64) -> bool {
        let Ok(Some(stored)) = read_settings_file::<StoredPresenceSettings>(from) else {
            return false;
        };
        self.save(stored.settings(), now_ms).is_ok()
    }

    /// Persists `settings` at `now_ms` and makes them current: sharing
    /// turned off hides from `now_ms`, and sharing that stays off keeps its
    /// time. A write that fails still turns off, for this run, whatever
    /// `settings` turn off -- failing closed -- and changes nothing else.
    fn save(&self, settings: PresenceSettings, now_ms: u64) -> Result<(), DesktopStateError> {
        let mut stored = self.stored.lock_unpoisoned();
        let next = StoredPresenceSettings::of(settings, stored.hidden_since_ms, now_ms);
        if let Err(error) = write_settings_file(&self.path, &next) {
            eprintln!("Hub desktop presence settings were not saved: {error}");
            let closed = PresenceSettings {
                share_status: stored.share_status && settings.share_status,
                typing_indicators: stored.typing_indicators && settings.typing_indicators,
            };
            *stored = StoredPresenceSettings::of(closed, stored.hidden_since_ms, now_ms);
            return Err(DesktopStateError::PresenceSettingsUnavailable);
        }
        *stored = next;
        Ok(())
    }
}

impl DesktopState {
    /// Applies the current settings to the app: sharing, with the time it
    /// was turned off, and typing indicators, each only when it differs
    /// from the app's.
    pub(super) fn apply_presence_settings(&self) {
        let settings = self.presence_settings.current();
        // PRIV-5: with sharing off an unchanged pkarr record keeps its signed
        // timestamp, so its republish does not say "online now" every 15 min.
        // The flag belongs to this account's app/endpoint, not the process.
        self.app
            .set_coarse_address_timestamps(!settings.share_status);
        let scoped = self.app.scoped_rooms();
        let hidden_since_ms = self.presence_settings.hidden_since_ms();
        if let Err(error) = scoped.set_presence_sharing(hidden_since_ms) {
            eprintln!("Hub desktop presence sharing was not applied: {error}");
        }
        scoped.set_typing_indicators(settings.typing_indicators);
    }

    /// This device's presence and typing settings (see the module doc).
    pub fn presence_settings(&self) -> PresenceSettings {
        self.presence_settings.current()
    }

    /// Persists `settings` and applies them at once (see the module doc).
    pub async fn set_presence_settings(
        &self,
        settings: PresenceSettings,
    ) -> Result<PresenceSettings, DesktopStateError> {
        let _operation = self.operations.write().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PresenceSettingsUnavailable);
        }
        let saved = self.presence_settings.save(settings, now_ms());
        // What the save turned off applies even when it failed.
        self.apply_presence_settings();
        saved.map(|()| settings)
    }

    /// Every member of `space_id` with its online presence, or with
    /// `channel_id` only the people in that voice channel now (plan slice
    /// S44f; see the module doc).
    pub async fn scoped_space_presence(
        &self,
        space_id: String,
        channel_id: Option<String>,
    ) -> Result<ScopedSpacePresenceResponse, DesktopStateError> {
        let mut trace = CommandTrace::start("space_presence");
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = channel_id
            .as_deref()
            .map(parse_scoped_channel_id)
            .transpose()?;
        let operation = self.operations.write().await;
        trace.locked();
        self.ready_account()?;
        let scoped = self.app.scoped_rooms();
        let members = match channel_id {
            // A call's few people, read outside the lock as every voice read is.
            Some(channel_id) => {
                drop(operation);
                scoped.voice_channel_presence(room_id, channel_id)
            }
            None => scoped.space_presence(room_id),
        }
        .map_err(map_scoped_projection_error)?;
        Ok(ScopedSpacePresenceResponse {
            members: members
                .into_iter()
                .map(scoped_member_presence_dto)
                .collect(),
            sharing: scoped.presence_sharing(),
        })
    }

    /// This device types in `channel_id` of `space_id`, or stops (plan
    /// slice S45c; see the module doc). Never unlocks the device: nothing
    /// is sent without a running network.
    pub fn scoped_set_typing(
        &self,
        space_id: String,
        channel_id: String,
        thread: Option<String>,
        typing: bool,
    ) -> Result<(), DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let thread = thread
            .as_deref()
            .map(super::scoped_spaces::parse_scoped_operation_id)
            .transpose()?;
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .set_thread_typing(room_id, channel_id, thread, typing)
            .map_err(map_scoped_room_error)
    }

    /// Who types in `channel_id` of `space_id` now (plan slice S45c; see the
    /// module doc).
    pub fn scoped_channel_typers(
        &self,
        space_id: String,
        channel_id: String,
        thread: Option<String>,
    ) -> Result<ScopedChannelTypers, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let thread = thread
            .as_deref()
            .map(super::scoped_spaces::parse_scoped_operation_id)
            .transpose()?;
        self.ready_account()?;
        // A chat-locked Space names no typer while the Locked chats session is closed.
        let account_ids = if self.chat_lock_blocks(hub_store::ChatLockTarget::room(room_id)) {
            Vec::new()
        } else {
            self.app
                .scoped_rooms()
                .thread_typers(room_id, channel_id, thread)
                .map_err(map_scoped_room_error)?
        };
        Ok(ScopedChannelTypers::from(&ScopedTypingChange {
            room_id,
            channel_id,
            thread,
            account_ids,
        }))
    }

    /// Every change of a text channel's typers (plan slice S45c).
    #[must_use]
    pub(crate) fn subscribe_typing(&self) -> broadcast::Receiver<ScopedTypingChange> {
        self.app.scoped_rooms().subscribe_typing()
    }

    /// Every text channel with typers now, for a subscriber that lagged.
    pub(crate) fn typing_snapshot(&self) -> Vec<ScopedTypingChange> {
        self.app
            .scoped_rooms()
            .typing_snapshot()
            .unwrap_or_default()
    }
}

// -- DTOs --

/// Every member of a Space with its online presence, and whether this
/// device shares its own status.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSpacePresenceResponse {
    members: Vec<ScopedMemberPresenceDto>,
    sharing: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedMemberPresenceDto {
    account_id: String,
    online: bool,
    #[serde(skip_serializing_if = "mirror_hint_absent")]
    mirror: bool,
    last_seen_ms: Option<u64>,
    link: Option<ScopedPeerLinkDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    activity: Option<ScopedActivityDto>,
}

/// What a member is doing now (owner-approved 2026-11-30): the bounded
/// display name and kind only, never a process path.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedActivityDto {
    kind: &'static str,
    name: String,
    started_at_ms: Option<u64>,
}

fn activity_dto(activity: &hub_app::PresenceActivity) -> ScopedActivityDto {
    ScopedActivityDto {
        kind: match activity.kind {
            hub_app::PresenceActivity::PLAYING => "playing",
            hub_app::PresenceActivity::LISTENING => "listening",
            _ => "using",
        },
        name: activity.label.as_str().to_owned(),
        started_at_ms: activity.started_at_ms,
    }
}

fn mirror_hint_absent(mirror: &bool) -> bool {
    !mirror
}

/// The link of this device's live session with a member: `path` is
/// `direct`, `relayed` or `unknown`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedPeerLinkDto {
    path: &'static str,
    rtt_ms: Option<u32>,
}

/// Who types in one text channel, the local account left out, the most
/// recent first: the `scoped-typing-changed` event's payload and
/// `scoped_channel_typers`' answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedChannelTypers {
    space_id: String,
    channel_id: String,
    /// docs/design/threads.md: the thread they type in; omitted for the
    /// channel itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    thread: Option<String>,
    account_ids: Vec<String>,
}

impl From<&ScopedTypingChange> for ScopedChannelTypers {
    fn from(change: &ScopedTypingChange) -> Self {
        Self {
            space_id: encode_id(change.room_id.as_bytes()),
            channel_id: encode_id(change.channel_id.as_bytes()),
            thread: change.thread.map(|thread| encode_id(thread.as_bytes())),
            account_ids: change
                .account_ids
                .iter()
                .map(|account_id| encode_id(account_id.as_bytes()))
                .collect(),
        }
    }
}

fn scoped_member_presence_dto(member: ScopedMemberPresence) -> ScopedMemberPresenceDto {
    ScopedMemberPresenceDto {
        account_id: encode_id(member.account_id.as_bytes()),
        online: member.online,
        mirror: member.mirror,
        last_seen_ms: member.last_seen_ms,
        link: member.link.map(scoped_peer_link_dto),
        activity: member.activity.as_ref().map(activity_dto),
    }
}

fn scoped_peer_link_dto(link: ScopedPeerLink) -> ScopedPeerLinkDto {
    let path = match link.path {
        HubTransportPath::Direct => "direct",
        HubTransportPath::Relay => "relayed",
        HubTransportPath::Unknown => "unknown",
    };
    ScopedPeerLinkDto {
        path,
        rtt_ms: link.rtt_ms,
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactPresenceResponse {
    account_id: String,
    local_device_id: String,
    local_device_generation: u32,
    captured_at_ms: u64,
    partial: bool,
    /// When the soonest online shown only from a direct answer ends: the
    /// reader reads again then, since no event says so.
    refresh_at_ms: Option<u64>,
    people: Vec<ContactPresenceDto>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ContactPresenceDto {
    account_id: String,
    state: &'static str,
    hidden: bool,
    last_seen_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    activity: Option<ScopedActivityDto>,
}

impl DesktopState {
    /// Local read of current accepted contacts and existing signed visible Space evidence.
    pub async fn contact_presence(&self) -> Result<ContactPresenceResponse, DesktopStateError> {
        let _operation = self.operations.write().await;
        let super::StartupAccount::Ready(identity) = self.ready_account()? else {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        };
        let context = super::NetworkOperationContext {
            session_id: self.session_id,
            network_generation: self.network_generation_value.load(Ordering::Acquire),
            identity,
        };
        let captured_at_ms = now_ms().min(MAX_JS_SAFE_INTEGER);
        let projection = self
            .app
            .project_ready_account(identity.account_id(), captured_at_ms)
            .map_err(|error| DesktopStateError::AccountProjection(Box::new(error)))?;
        let wanted: Vec<_> = projection
            .account
            .contacts
            .iter()
            .filter(|contact| contact.state == hub_app::AccountContactState::Accepted)
            .map(|contact| contact.account_id)
            .collect();
        let (rows, partial) = self
            .app
            .scoped_rooms()
            .contact_visible_presence(&wanted)
            .map_err(map_scoped_projection_error)?;
        let activity = self
            .app
            .activity()
            .history_page(identity.account_id(), None, 100)
            .map_err(|error| {
                tracing::warn!(
                    operation = "contact_presence",
                    cause = %error,
                    "activity query failed"
                );
                DesktopStateError::ActivityProjection
            })?;
        let confirmed = confirmed_local_contacts(
            &activity.items,
            identity.device_id(),
            identity.device_generation(),
            &wanted,
        );
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let local = identity.account_id();
        let rows: Vec<_> = rows
            .iter()
            .map(|row| {
                let account = row.account_id;
                let direct = self
                    .app
                    .direct_contact_online_until(local, account, captured_at_ms);
                contact_presence_row(row, partial, direct, confirmed.get(&account).copied())
            })
            .collect();
        let refresh_at_ms = rows.iter().filter_map(|row| row.direct_until).min();
        Ok(ContactPresenceResponse {
            account_id: encode_id(local.as_bytes()),
            local_device_id: encode_id(identity.device_id().as_bytes()),
            local_device_generation: identity.device_generation(),
            captured_at_ms,
            partial,
            refresh_at_ms: refresh_at_ms.map(|at| at.min(MAX_JS_SAFE_INTEGER)),
            people: rows.into_iter().map(|row| row.dto).collect(),
        })
    }
}

/// One contact's row, and until when it shows online only from a direct answer.
struct ContactPresenceRow {
    dto: ContactPresenceDto,
    direct_until: Option<u64>,
}

/// Test round 0.0.1 #3: a friend shares no Space, or no fresh Space state of
/// it arrived yet, while it answers this device over a live direct link (its
/// packet or its receipt within `hub_app`'s direct contact window, `direct`):
/// it shows online. A hidden or blocked friend never does, and neither does a
/// partial read, whose rows the reader takes as offline evidence only.
fn contact_presence_row(
    row: &hub_app::ScopedContactPresence,
    partial: bool,
    direct: Option<u64>,
    confirmed: Option<u64>,
) -> ContactPresenceRow {
    let direct_until = direct.filter(|_| !row.online && !row.hidden && !partial);
    let online = row.visibly_online(partial, direct);
    let state = if online {
        "online"
    } else if row.hidden || row.visibility_known {
        "offline"
    } else {
        "unknown"
    };
    // HIDDEN and unknown DM-only visibility never borrow activity evidence.
    let last_seen_ms = if row.hidden || !row.visibility_known || online {
        None
    } else {
        row.last_seen_ms.max(confirmed)
    };
    ContactPresenceRow {
        dto: ContactPresenceDto {
            account_id: encode_id(row.account_id.as_bytes()),
            state,
            hidden: row.hidden,
            last_seen_ms: last_seen_ms.map(|seen| seen.min(MAX_JS_SAFE_INTEGER)),
            activity: (online && !row.hidden)
                .then(|| row.activity.as_ref().map(activity_dto))
                .flatten(),
        },
        direct_until,
    }
}

fn confirmed_local_contacts(
    items: &[hub_app::NetworkActivityItem],
    observer: hub_core::ids::DeviceId,
    generation: u32,
    wanted: &[hub_core::ids::AccountId],
) -> std::collections::BTreeMap<hub_core::ids::AccountId, u64> {
    let wanted: std::collections::BTreeSet<_> = wanted.iter().copied().collect();
    let mut confirmed = std::collections::BTreeMap::new();
    for item in items {
        if item.author_device_id != observer
            || item.author_device_generation != generation
            || !wanted.contains(&item.peer_account)
        {
            continue;
        }
        let seen = match (item.direction, item.state) {
            (
                hub_core::wire::ActivityDirection::RECEIVED,
                hub_app::NetworkActivityState::Received,
            ) => Some(item.created_at_ms),
            (hub_core::wire::ActivityDirection::SENT, hub_app::NetworkActivityState::Received) => {
                item.local_delivery
                    .and_then(|delivery| delivery.terminal_at_ms)
            }
            _ => None,
        };
        if let Some(seen) = seen {
            confirmed
                .entry(item.peer_account)
                .and_modify(|last: &mut u64| *last = (*last).max(seen))
                .or_insert(seen);
        }
    }
    confirmed
}

#[cfg(test)]
mod tests {
    use hub_core::ids::{AccountId, RoomChannelId, RoomId};

    use super::*;

    #[test]
    fn a_missing_settings_file_is_both_on() {
        let directory = tempfile::tempdir().unwrap();
        let settings = DesktopPresenceSettings::open(directory.path());
        assert_eq!(
            settings.current(),
            PresenceSettings {
                share_status: true,
                typing_indicators: true,
            }
        );
        assert_eq!(settings.hidden_since_ms(), None);
        assert!(!directory.path().join(PRESENCE_SETTINGS_FILE).exists());
    }

    /// Review finding P-2: sharing turned off keeps the time it was turned
    /// off across saves and restarts, until it is turned on again.
    #[test]
    fn saved_settings_read_back_with_the_time_sharing_turned_off() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(PRESENCE_SETTINGS_FILE);
        let settings = DesktopPresenceSettings::open(directory.path());
        let hidden = PresenceSettings {
            share_status: false,
            typing_indicators: true,
        };
        settings.save(hidden, 1_000).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"value":{"hiddenSinceMs":1000,"shareStatus":false,"typingIndicators":true},"version":1}"#
        );
        let reopened = DesktopPresenceSettings::open(directory.path());
        assert_eq!(reopened.current(), hidden);
        assert_eq!(reopened.hidden_since_ms(), Some(1_000));

        let still_hidden = PresenceSettings {
            share_status: false,
            typing_indicators: false,
        };
        reopened.save(still_hidden, 2_000).unwrap();
        assert_eq!(reopened.hidden_since_ms(), Some(1_000));

        reopened.save(PresenceSettings::default(), 3_000).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"value":{"shareStatus":true,"typingIndicators":true},"version":1}"#
        );
        assert_eq!(reopened.hidden_since_ms(), None);
        assert!(!directory.path().join("presence-settings.json.tmp").exists());
    }

    /// Review finding D-4: a file that is there but does not parse -- torn
    /// by a power loss, say -- fails closed: sharing and typing indicators
    /// off, hidden from the open.
    #[test]
    fn an_invalid_settings_file_fails_closed() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(PRESENCE_SETTINGS_FILE);
        for contents in [
            Vec::new(),
            vec![0; 48],
            b"not json".to_vec(),
            br#"{"shareStatus":false}"#.to_vec(),
            br#"{"shareStatus":"no","typingIndicators":true}"#.to_vec(),
            br#"{"shareStatus":false,"typingIndicators":false,"extra":1}"#.to_vec(),
        ] {
            std::fs::write(&path, &contents).unwrap();
            let settings = DesktopPresenceSettings::open(directory.path());
            assert_eq!(
                settings.current(),
                PresenceSettings {
                    share_status: false,
                    typing_indicators: false,
                },
                "{}",
                String::from_utf8_lossy(&contents)
            );
            assert!(settings.hidden_since_ms().is_some());
        }
    }

    /// A file naming sharing off without its time hides from the open.
    #[test]
    fn sharing_off_without_its_time_hides_from_the_open() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(PRESENCE_SETTINGS_FILE);
        std::fs::write(&path, br#"{"shareStatus":false,"typingIndicators":true}"#).unwrap();
        let before_ms = now_ms();
        let settings = DesktopPresenceSettings::open(directory.path());
        assert!(!settings.current().share_status);
        let since = settings.hidden_since_ms().expect("hidden since the open");
        assert!(since >= before_ms);
    }

    /// Review finding R2-4: a time sharing turned off that lies in the
    /// future -- the clock ran ahead then -- is the open's time instead, kept
    /// from then on.
    #[test]
    fn a_future_time_sharing_turned_off_becomes_the_open_s() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(PRESENCE_SETTINGS_FILE);
        let ahead_ms = now_ms() + 10 * 24 * 60 * 60 * 1_000;
        let stored = StoredPresenceSettings {
            share_status: false,
            typing_indicators: true,
            hidden_since_ms: Some(ahead_ms),
        };
        write_settings_file(&path, &stored).unwrap();
        let settings = DesktopPresenceSettings::open(directory.path());
        let since = settings.hidden_since_ms().expect("hidden since the open");
        assert!(since < ahead_ms);
        let kept = read_settings_file::<StoredPresenceSettings>(&path).unwrap();
        assert_eq!(kept.and_then(|kept| kept.hidden_since_ms), Some(since));
    }

    /// Review finding D-4: a save that fails still turns off, for this run,
    /// what it turns off -- here sharing, in the app too -- and reports the
    /// failure; it never turns anything on.
    #[tokio::test]
    async fn a_failed_save_still_turns_off_what_it_turns_off() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let data_dir = state.app.store().data_dir().to_path_buf();
        // The staged file cannot be created where a directory stands.
        std::fs::create_dir(data_dir.join("presence-settings.json.tmp")).unwrap();

        let hidden = PresenceSettings {
            share_status: false,
            typing_indicators: true,
        };
        let failed = state.set_presence_settings(hidden).await;
        assert!(matches!(
            failed,
            Err(DesktopStateError::PresenceSettingsUnavailable)
        ));
        assert_eq!(state.presence_settings(), hidden);
        assert!(!state.app.scoped_rooms().presence_sharing());

        let shared = state
            .set_presence_settings(PresenceSettings::default())
            .await;
        assert!(shared.is_err());
        assert_eq!(
            state.presence_settings(),
            hidden,
            "nothing turns on unsaved"
        );
        assert!(!data_dir.join(PRESENCE_SETTINGS_FILE).exists());
    }

    /// PRIV-5: sharing off makes an unchanged address record keep its signed
    /// timestamp; turning sharing on publishes fresh ones again.
    #[tokio::test]
    async fn share_status_off_coarsens_the_address_record_timestamp() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let other_directory = tempfile::tempdir().unwrap();
        let other = DesktopState::open(Some(other_directory.path())).unwrap();
        let hidden = PresenceSettings {
            share_status: false,
            typing_indicators: true,
        };
        state.set_presence_settings(hidden).await.unwrap();
        assert!(state.app.coarse_address_timestamps());
        assert!(
            !other.app.coarse_address_timestamps(),
            "another account's endpoint must keep its own flag"
        );
        state
            .set_presence_settings(PresenceSettings::default())
            .await
            .unwrap();
        assert!(!state.app.coarse_address_timestamps());
    }

    #[tokio::test]
    async fn settings_apply_to_the_app_and_persist() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        assert_eq!(state.presence_settings(), PresenceSettings::default());
        assert!(state.app.scoped_rooms().presence_sharing());
        assert!(state.app.scoped_rooms().typing_indicators());

        let chosen = PresenceSettings {
            share_status: false,
            typing_indicators: false,
        };
        assert_eq!(state.set_presence_settings(chosen).await.unwrap(), chosen);
        assert!(!state.app.scoped_rooms().presence_sharing());
        assert!(!state.app.scoped_rooms().typing_indicators());
        assert_eq!(
            serde_json::to_value(state.presence_settings()).unwrap(),
            serde_json::json!({ "shareStatus": false, "typingIndicators": false })
        );
        drop(state);

        let reopened = DesktopState::open(Some(directory.path())).unwrap();
        assert_eq!(reopened.presence_settings(), chosen);
        assert!(!reopened.app.scoped_rooms().presence_sharing());
        assert!(!reopened.app.scoped_rooms().typing_indicators());
    }

    /// Going offline without a network, as a shutdown before any start
    /// does, sends nothing and changes no setting.
    #[tokio::test]
    async fn going_offline_without_a_network_is_harmless() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.app.scoped_rooms().go_offline();
        let _ = state.shutdown_network().await;
        assert!(state.app.scoped_rooms().presence_sharing());
        assert_eq!(state.presence_settings(), PresenceSettings::default());
    }

    #[test]
    fn presence_dto_names_every_field_and_path() {
        let account_id = AccountId::from_bytes([7; AccountId::BYTE_LEN]);
        let member = |online, last_seen_ms, link| ScopedMemberPresence {
            account_id,
            online,
            mirror: false,
            last_seen_ms,
            link,
            activity: None,
        };
        let link = |path, rtt_ms| ScopedPeerLink { path, rtt_ms };
        let response = ScopedSpacePresenceResponse {
            members: vec![
                scoped_member_presence_dto(member(
                    true,
                    Some(1_000),
                    Some(link(HubTransportPath::Direct, Some(24))),
                )),
                scoped_member_presence_dto(member(
                    true,
                    None,
                    Some(link(HubTransportPath::Relay, None)),
                )),
                scoped_member_presence_dto(member(
                    true,
                    None,
                    Some(link(HubTransportPath::Unknown, Some(3))),
                )),
                scoped_member_presence_dto(member(false, Some(2_000), None)),
            ],
            sharing: true,
        };
        let id = encode_id(account_id.as_bytes());
        assert_eq!(
            serde_json::to_value(response).unwrap(),
            serde_json::json!({
                "members": [
                    {
                        "accountId": id,
                        "online": true,
                        "lastSeenMs": 1_000,
                        "link": { "path": "direct", "rttMs": 24 },
                    },
                    {
                        "accountId": id,
                        "online": true,
                        "lastSeenMs": null,
                        "link": { "path": "relayed", "rttMs": null },
                    },
                    {
                        "accountId": id,
                        "online": true,
                        "lastSeenMs": null,
                        "link": { "path": "unknown", "rttMs": 3 },
                    },
                    {
                        "accountId": id,
                        "online": false,
                        "lastSeenMs": 2_000,
                        "link": null,
                    },
                ],
                "sharing": true,
            })
        );
    }

    /// Review finding D-1: one channel's typers, as the event and
    /// `scoped_channel_typers` carry them, in the order given.
    #[test]
    fn channel_typers_carry_their_ids_in_order() {
        let account = |byte| AccountId::from_bytes([byte; AccountId::BYTE_LEN]);
        let change = ScopedTypingChange {
            room_id: RoomId::from_bytes([1; RoomId::BYTE_LEN]),
            channel_id: RoomChannelId::from_bytes([2; RoomChannelId::BYTE_LEN]),
            thread: None,
            account_ids: vec![account(4), account(3)],
        };
        assert_eq!(
            serde_json::to_value(ScopedChannelTypers::from(&change)).unwrap(),
            serde_json::json!({
                "spaceId": encode_id(change.room_id.as_bytes()),
                "channelId": encode_id(change.channel_id.as_bytes()),
                "accountIds": [
                    encode_id(change.account_ids[0].as_bytes()),
                    encode_id(change.account_ids[1].as_bytes()),
                ],
            })
        );
    }

    /// Review finding D-1: `scoped_channel_typers` refuses a malformed id
    /// and answers only for a ready account.
    #[tokio::test]
    async fn channel_typers_need_valid_ids_and_a_ready_account() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let space_id = encode_id(&[1; 32]);
        let channel_id = encode_id(&[2; 32]);
        let malformed = state.scoped_channel_typers("space".to_owned(), channel_id.clone(), None);
        assert!(malformed.is_err());
        assert!(
            state
                .scoped_channel_typers(space_id, channel_id, None)
                .is_err()
        );
    }

    /// A call's presence refuses a malformed channel id and answers only for
    /// a ready account.
    #[tokio::test]
    async fn call_presence_needs_a_valid_channel_and_a_ready_account() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let space_id = encode_id(&[1; 32]);
        let malformed = Some("channel".to_owned());
        let refused = state.scoped_space_presence(space_id.clone(), malformed);
        assert!(matches!(
            refused.await,
            Err(DesktopStateError::Scoped(
                crate::state::ScopedErrorKind::InvalidInput
            ))
        ));
        let channel_id = Some(encode_id(&[2; 32]));
        let unready = state.scoped_space_presence(space_id, channel_id).await;
        assert!(matches!(
            unready,
            Err(DesktopStateError::FriendNetworkUnavailable)
        ));
    }
}

#[cfg(test)]
mod contact_observation_tests {
    use super::*;
    use hub_core::ids::{AccountId, DeliveryId, DeviceId, PacketId};
    fn item() -> hub_app::NetworkActivityItem {
        hub_app::NetworkActivityItem {
            author_device_id: DeviceId::from_bytes([2; 32]),
            author_device_generation: 1,
            direction: hub_core::wire::ActivityDirection::SENT,
            peer_account: AccountId::from_bytes([3; 32]),
            delivery_id: DeliveryId::from_bytes([4; 16]),
            packet_id: PacketId::from_bytes([5; 32]),
            delivery_revision: 0,
            packet_kind: hub_core::wire::PacketKind::GENERIC,
            content_type: hub_core::wire::ContentType::new("text/plain".to_owned()).unwrap(),
            byte_count: 1,
            created_at_ms: 999_999,
            state: hub_app::NetworkActivityState::Received,
            reason: hub_app::NetworkActivityReason::None,
            local_delivery: Some(hub_app::LocalDeliveryDetails {
                attempt_count: 1,
                last_attempt_at_ms: Some(100),
                next_retry_at_ms: None,
                terminal_at_ms: Some(200),
                mailbox_stored: false,
                progress: None,
            }),
        }
    }
    #[test]
    fn confirmed_delivery_uses_local_terminal_time_never_authored_creation_or_failed_attempt() {
        let sent = item();
        let mut failed = item();
        failed.state = hub_app::NetworkActivityState::Failed;
        failed.local_delivery.as_mut().unwrap().terminal_at_ms = Some(900);
        let mut unconfirmed = item();
        unconfirmed.state = hub_app::NetworkActivityState::Sent;
        unconfirmed.local_delivery.as_mut().unwrap().terminal_at_ms = Some(8000);
        let result = confirmed_local_contacts(
            &[sent.clone(), failed, unconfirmed],
            sent.author_device_id,
            1,
            &[sent.peer_account],
        );
        assert_eq!(result.get(&sent.peer_account), Some(&200));
    }
    #[test]
    fn own_received_receipt_can_supply_time_but_wrong_actor_generation_and_peer_cannot() {
        let mut received = item();
        received.direction = hub_core::wire::ActivityDirection::RECEIVED;
        received.state = hub_app::NetworkActivityState::Received;
        received.created_at_ms = 300;
        let mut sibling = received.clone();
        sibling.author_device_id = DeviceId::from_bytes([9; 32]);
        sibling.created_at_ms = 900;
        let mut retired = received.clone();
        retired.author_device_generation = 2;
        retired.created_at_ms = 1000;
        let mut other = received.clone();
        other.peer_account = AccountId::from_bytes([8; 32]);
        other.created_at_ms = 2000;
        let result = confirmed_local_contacts(
            &[received.clone(), sibling, retired, other],
            received.author_device_id,
            1,
            &[received.peer_account],
        );
        assert_eq!(result.len(), 1);
        assert_eq!(result.get(&received.peer_account), Some(&300));
    }
    fn contact(
        online: bool,
        hidden: bool,
        visibility_known: bool,
    ) -> hub_app::ScopedContactPresence {
        hub_app::ScopedContactPresence {
            account_id: AccountId::from_bytes([3; 32]),
            online,
            hidden,
            visibility_known,
            last_seen_ms: visibility_known.then_some(100),
            activity: None,
        }
    }
    /// Test round 0.0.1 #3: a friend chatting over a live direct link with no
    /// fresh Space state of it showed offline. Its direct answer shows it online.
    #[test]
    fn a_poke_and_the_dot_agree_without_a_pooled_dm_connection() {
        for (row, partial, direct) in [
            (contact(true, false, true), false, None),
            (contact(false, false, false), false, Some(900)),
            (contact(false, true, true), false, Some(900)),
            (contact(false, false, true), true, Some(900)),
        ] {
            let shown = contact_presence_row(&row, partial, direct, None);
            assert_eq!(
                shown.dto.state == "online",
                row.visibly_online(partial, direct)
            );
        }
    }

    #[test]
    fn a_direct_answer_shows_a_dm_only_friend_online_until_its_window_ends() {
        let dm_only = contact_presence_row(&contact(false, false, false), false, Some(900), None);
        assert_eq!(dm_only.dto.state, "online");
        assert_eq!(dm_only.dto.last_seen_ms, None);
        assert_eq!(dm_only.direct_until, Some(900));
        let known = contact_presence_row(&contact(false, false, true), false, Some(900), Some(200));
        assert_eq!((known.dto.state, known.dto.last_seen_ms), ("online", None));
        let silent = contact_presence_row(&contact(false, false, false), false, None, Some(200));
        assert_eq!(silent.dto.state, "unknown");
        let seen = contact_presence_row(&contact(false, false, true), false, None, Some(200));
        assert_eq!(
            (seen.dto.state, seen.dto.last_seen_ms),
            ("offline", Some(200))
        );
        // Space evidence alone needs no read at the window's end.
        let space_online =
            contact_presence_row(&contact(true, false, true), false, Some(900), None);
        assert_eq!(
            (space_online.dto.state, space_online.direct_until),
            ("online", None)
        );
    }
    #[test]
    fn a_hidden_friend_or_a_partial_read_never_shows_online_from_a_direct_answer() {
        let hidden = contact_presence_row(&contact(false, true, false), false, Some(900), None);
        assert_eq!((hidden.dto.state, hidden.direct_until), ("offline", None));
        assert_eq!(hidden.dto.last_seen_ms, None);
        let partial = contact_presence_row(&contact(false, false, false), true, Some(900), None);
        assert_eq!((partial.dto.state, partial.direct_until), ("unknown", None));
    }
    #[test]
    fn large_contact_selection_preserves_latest_receipt_and_excludes_removed_peer() {
        let sent = item();
        let mut wanted: Vec<_> = (0..1022_u32)
            .map(|index| {
                let mut bytes = [0; 32];
                bytes[..4].copy_from_slice(&index.to_le_bytes());
                AccountId::from_bytes(bytes)
            })
            .collect();
        wanted.push(sent.peer_account);
        wanted.push(sent.peer_account);
        let mut received = sent.clone();
        received.direction = hub_core::wire::ActivityDirection::RECEIVED;
        received.created_at_ms = 300;
        let mut removed = received.clone();
        removed.peer_account = AccountId::from_bytes([8; 32]);
        removed.created_at_ms = 900;
        let result = confirmed_local_contacts(
            &[received, removed, sent.clone()],
            sent.author_device_id,
            1,
            &wanted,
        );
        assert_eq!(result.len(), 1);
        assert_eq!(result.get(&sent.peer_account), Some(&300));
    }
}
