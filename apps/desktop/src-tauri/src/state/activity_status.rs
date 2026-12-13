//! Owner-approved activity status (2026-11-30), desktop detection.
//!
//! ## Privacy
//!
//! The raw process list is read here, matched against the bundled catalog
//! and this device's own entries, and dropped. Only the matched display name
//! ("Counter-Strike 2"), its kind ("playing", "listening", "using") and an
//! optional start time may enter a signed presence state, through the
//! existing extension region (`hub_core::presence_state::PresenceActivity`).
//! Nothing is persisted on the wire; the settings below are local. The master
//! switch is off by default, a hidden app and music's own switch are filtered
//! before anything is shared, and "friends" shares only in Spaces whose
//! other current members are all accepted friends. Music is read only from
//! the allow-listed players below, never from a browser: a browser tab's
//! media title can name anything the person watches.
//!
//! ## Settings
//!
//! `activity-settings.json` in the data directory. A missing file is the
//! private default (off, friends while it is on, music on). A corrupt file
//! is logged and falls back to the same default, never failing the app open.
//! Bounds: [`MAX_ACTIVITY_HIDDEN_APPS`] hidden keys, [`MAX_ACTIVITY_CUSTOM_APPS`]
//! custom entries, [`MAX_ACTIVITY_SPACES`] chosen Space ids; each custom name
//! is at most [`MAX_ACTIVITY_CUSTOM_NAME_BYTES`] and each executable match at
//! most [`MAX_ACTIVITY_CUSTOM_MATCH_BYTES`]. Bound class: local preference
//! file, freed by removing an entry; invalid entries are dropped on read and
//! clamped on save rather than bricking the page.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Mutex,
};

use hub_app::{PresenceActivity, ScopedActivityAudience};
use hub_core::ids::{AccountId, RoomId};
use serde::{Deserialize, Serialize};

use super::settings_file::{read_settings_file, write_settings_file};
use super::{DesktopState, DesktopStateError, now_ms};

const ACTIVITY_SETTINGS_FILE: &str = "activity-settings.json";

/// Bound class: local preference list; adding one is the only way in, and
/// removing one frees it. The UI offers the catalog and custom apps.
pub(crate) const MAX_ACTIVITY_HIDDEN_APPS: usize = 256;
/// Bound class: local preference list; see [`MAX_ACTIVITY_HIDDEN_APPS`].
pub(crate) const MAX_ACTIVITY_CUSTOM_APPS: usize = 64;
/// Bound class: local preference list of chosen Spaces; see
/// [`MAX_ACTIVITY_HIDDEN_APPS`].
pub(crate) const MAX_ACTIVITY_SPACES: usize = 256;
/// Bound class: one custom entry's display name, a local preference.
pub(crate) const MAX_ACTIVITY_CUSTOM_NAME_BYTES: usize = 64;
/// Bound class: one custom entry's executable match, a local preference.
pub(crate) const MAX_ACTIVITY_CUSTOM_MATCH_BYTES: usize = 128;

/// The only players whose media sessions may be shared, matched exactly
/// (case-insensitively) against the known IDs, never by substring: a Win32
/// player's executable name (the AUMID's last path component), a packaged
/// player's package name (the AUMID before its publisher hash), or an MPRIS
/// player name (the bus name after `org.mpris.MediaPlayer2.`, without an
/// `.instance…` suffix). Spotify, Apple Music/iTunes, foobar2000, MusicBee,
/// Winamp, AIMP, Tidal, Deezer and Amazon Music. Browsers and players of
/// arbitrary files or videos (VLC, YouTube Music clients) are not here by
/// design: their titles may name a private file or any video.
const MUSIC_WIN32_EXECUTABLES: &[&str] = &[
    "spotify.exe",
    "itunes.exe",
    "foobar2000.exe",
    "musicbee.exe",
    "winamp.exe",
    "aimp.exe",
    "tidal.exe",
    "deezer.exe",
    "amazon music.exe",
];
const MUSIC_PACKAGE_NAMES: &[&str] = &[
    "spotifyab.spotifymusic",
    "appleinc.applemusicwin",
    "appleinc.itunes",
    "amazon.comservicesllc.amazonmusic",
];
const MUSIC_MPRIS_PLAYERS: &[&str] = &["spotify", "tidal-hifi", "deezer"];

/// The friends-only audience: a room is eligible only while every current
/// member is the local account or an accepted friend. Pure, so a membership
/// change is judged the same way on an event as on the 15 s sample.
fn friends_only_rooms(
    rooms: impl IntoIterator<Item = (RoomId, Vec<(AccountId, bool)>)>,
    friends: &BTreeSet<AccountId>,
) -> BTreeSet<RoomId> {
    rooms
        .into_iter()
        .filter(|(_, members)| {
            members
                .iter()
                .all(|(account_id, is_local)| *is_local || friends.contains(account_id))
        })
        .map(|(room_id, _)| room_id)
        .collect()
}

/// Whether `source`, a Windows AUMID or an MPRIS bus name, is exactly one of
/// the allow-listed players' IDs. A browser or unknown player is never a
/// music source, whatever its title says.
pub(crate) fn is_allowed_music_source(source: &str) -> bool {
    let source = source.trim().to_lowercase();
    if let Some(player) = source.strip_prefix("org.mpris.mediaplayer2.") {
        let player = match player.split_once(".instance") {
            Some((player, instance))
                if !instance.is_empty() && instance.chars().all(|c| c.is_ascii_digit()) =>
            {
                player
            }
            _ => player,
        };
        return MUSIC_MPRIS_PLAYERS.contains(&player);
    }
    if let Some((family, app)) = source.split_once('!') {
        let Some((name, publisher)) = family.rsplit_once('_') else {
            return false;
        };
        return !app.is_empty() && !publisher.is_empty() && MUSIC_PACKAGE_NAMES.contains(&name);
    }
    let executable = source.rsplit(['\\', '/']).next().unwrap_or_default();
    MUSIC_WIN32_EXECUTABLES.contains(&executable)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityKind {
    Playing,
    Listening,
    Using,
}

impl ActivityKind {
    fn wire(self) -> u8 {
        match self {
            Self::Playing => PresenceActivity::PLAYING,
            Self::Listening => PresenceActivity::LISTENING,
            Self::Using => PresenceActivity::USING,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityShareWith {
    Everyone,
    Friends,
    Spaces,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomActivity {
    pub name: String,
    pub kind: ActivityKind,
    /// The executable name to match, case-insensitive, with or without
    /// `.exe`; never shown to other people.
    pub executable: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivitySettings {
    pub enabled: bool,
    pub share_with: ActivityShareWith,
    #[serde(default)]
    pub space_ids: Vec<String>,
    #[serde(default)]
    pub hidden_apps: Vec<String>,
    pub share_music: bool,
    #[serde(default)]
    pub custom_apps: Vec<CustomActivity>,
}

impl Default for ActivitySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            share_with: ActivityShareWith::Friends,
            space_ids: Vec::new(),
            hidden_apps: Vec::new(),
            share_music: true,
            custom_apps: Vec::new(),
        }
    }
}

impl ActivitySettings {
    /// The settings this device can actually apply: lists deduplicated and
    /// bounded, invalid custom entries dropped, strings trimmed. A corrupt
    /// value never stops the app.
    fn sanitized(mut self) -> Self {
        self.space_ids = dedup_bounded(self.space_ids, MAX_ACTIVITY_SPACES, |id| {
            !id.is_empty() && id.len() <= 64
        });
        self.hidden_apps = dedup_bounded(self.hidden_apps, MAX_ACTIVITY_HIDDEN_APPS, |key| {
            !key.is_empty() && key.len() <= MAX_ACTIVITY_CUSTOM_MATCH_BYTES
        });
        for entry in &mut self.custom_apps {
            entry.name = entry.name.trim().to_owned();
            entry.executable = entry.executable.trim().to_owned();
        }
        self.custom_apps.retain(|entry| {
            !entry.name.is_empty()
                && entry.name.len() <= MAX_ACTIVITY_CUSTOM_NAME_BYTES
                && !entry.executable.is_empty()
                && entry.executable.len() <= MAX_ACTIVITY_CUSTOM_MATCH_BYTES
                && entry.kind != ActivityKind::Listening
        });
        let mut seen = BTreeSet::new();
        self.custom_apps.retain(|entry| {
            let key = normalize_name(&entry.executable);
            !key.is_empty() && seen.insert(key)
        });
        self.custom_apps.truncate(MAX_ACTIVITY_CUSTOM_APPS);
        self
    }
}

fn dedup_bounded(values: Vec<String>, limit: usize, valid: impl Fn(&str) -> bool) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .map(|value| value.trim().to_owned())
        .filter(|value| valid(value) && seen.insert(value.to_lowercase()))
        .take(limit)
        .collect()
}

#[derive(Debug, Deserialize)]
struct CatalogFile {
    version: u8,
    entries: Vec<CatalogEntry>,
}

#[derive(Clone, Debug, Deserialize)]
struct CatalogEntry {
    id: String,
    name: String,
    kind: ActivityKind,
    matches: Vec<String>,
}

#[derive(Debug)]
struct Catalog {
    entries: Vec<CatalogEntry>,
}

static CATALOG: std::sync::LazyLock<Catalog> = std::sync::LazyLock::new(|| {
    let file: CatalogFile =
        serde_json::from_str(include_str!("../../assets/activity-catalog.json"))
            .expect("the bundled activity catalog is valid JSON");
    assert_eq!(file.version, 1, "unknown bundled activity catalog version");
    Catalog {
        entries: file.entries,
    }
});

/// One local sample's matched activity. The raw process list never becomes
/// one of these; only the catalog entry's own display name does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DetectedActivity {
    pub key: String,
    pub name: String,
    pub kind: ActivityKind,
    pub started_at_ms: Option<u64>,
}

/// What the OS media session says is playing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MusicNow {
    pub title: String,
    pub source: String,
    pub position_ms: Option<u64>,
}

fn normalize_name(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim()
        .to_lowercase();
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    let base = base.strip_suffix(".app").unwrap_or(base);
    base.trim().to_owned()
}

fn normalize_title(title: &str) -> String {
    title.trim().to_lowercase()
}

fn custom_key(entry: &CustomActivity) -> String {
    format!("custom:{}", normalize_name(&entry.executable))
}

fn catalog_matches(entry: &CatalogEntry, running: &BTreeSet<String>) -> bool {
    entry
        .matches
        .iter()
        .any(|candidate| running.contains(&normalize_name(candidate)))
}

/// Games take precedence over music, then other apps. Within each kind,
/// the bundled catalog and then custom entries break ties in list order.
pub(crate) fn choose_activity(
    process_names: &[String],
    music: Option<&MusicNow>,
    settings: &ActivitySettings,
    now_ms: u64,
) -> Option<DetectedActivity> {
    let running: BTreeSet<String> = process_names
        .iter()
        .map(|name| normalize_name(name))
        .filter(|name| !name.is_empty())
        .collect();
    if let Some(game) = matching_process(ActivityKind::Playing, &running, settings, now_ms) {
        return Some(game);
    }
    if settings.share_music
        && let Some(music) = music.filter(|music| is_allowed_music_source(&music.source))
    {
        let title = music.title.trim();
        if !title.is_empty() {
            let started_at_ms = music
                .position_ms
                .filter(|position| *position > 0)
                .map(|position| now_ms.saturating_sub(position))
                .or(Some(now_ms));
            return Some(DetectedActivity {
                // Source + title: a track change resets the start time even
                // when the same player keeps playing.
                key: format!(
                    "music:{}:{}",
                    normalize_name(&music.source),
                    normalize_title(title)
                ),
                name: title.to_owned(),
                kind: ActivityKind::Listening,
                started_at_ms,
            });
        }
    }
    matching_process(ActivityKind::Using, &running, settings, now_ms)
}

fn matching_process(
    kind: ActivityKind,
    running: &BTreeSet<String>,
    settings: &ActivitySettings,
    now_ms: u64,
) -> Option<DetectedActivity> {
    for entry in &CATALOG.entries {
        if entry.kind != kind || settings.hidden_apps.contains(&entry.id) {
            continue;
        }
        if catalog_matches(entry, running) {
            return Some(DetectedActivity {
                key: entry.id.clone(),
                name: entry.name.clone(),
                kind: entry.kind,
                started_at_ms: Some(now_ms),
            });
        }
    }
    for entry in &settings.custom_apps {
        if entry.kind != kind || !running.contains(&normalize_name(&entry.executable)) {
            continue;
        }
        let key = custom_key(entry);
        if !settings.hidden_apps.contains(&key) {
            return Some(DetectedActivity {
                key,
                name: entry.name.trim().to_owned(),
                kind: entry.kind,
                started_at_ms: Some(now_ms),
            });
        }
    }
    None
}

/// Keep the start time across samples of the same activity; a new activity
/// starts now. Pure.
pub(crate) fn keep_started(
    previous: Option<&DetectedActivity>,
    next: DetectedActivity,
    now_ms: u64,
) -> DetectedActivity {
    let started_at_ms = match previous {
        Some(previous) if previous.key == next.key => previous.started_at_ms.or(Some(now_ms)),
        _ => next.started_at_ms.or(Some(now_ms)),
    };
    DetectedActivity {
        started_at_ms,
        ..next
    }
}

/// What others may see of `detected` under `settings` (pure): the master
/// switch off sends nothing, a hidden key sends nothing, music off sends no
/// listening activity, and the label is cleaned, bounded and validated
/// before it is signed.
pub(crate) fn shareable_activity(
    settings: &ActivitySettings,
    detected: Option<&DetectedActivity>,
) -> Option<PresenceActivity> {
    if !settings.enabled {
        return None;
    }
    let detected = detected?;
    if settings
        .hidden_apps
        .iter()
        .any(|hidden| hidden == &detected.key)
    {
        return None;
    }
    if detected.kind == ActivityKind::Listening && !settings.share_music {
        return None;
    }
    PresenceActivity::from_display_name(
        detected.kind.wire(),
        &detected.name,
        detected.started_at_ms,
    )
}

/// A view of one catalog entry for Settings' hide list.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityCatalogEntryView {
    pub key: String,
    pub name: String,
    pub kind: ActivityKind,
}

/// What other people would see now, for Settings' live preview.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityStatusView {
    pub enabled: bool,
    pub activity: Option<ActivityView>,
    pub checked_at_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityView {
    pub kind: ActivityKind,
    pub name: String,
    pub started_at_ms: Option<u64>,
}

impl ActivityView {
    fn of(activity: &PresenceActivity) -> Self {
        let kind = match activity.kind {
            PresenceActivity::PLAYING => ActivityKind::Playing,
            PresenceActivity::LISTENING => ActivityKind::Listening,
            _ => ActivityKind::Using,
        };
        Self {
            kind,
            name: activity.label.as_str().to_owned(),
            started_at_ms: activity.started_at_ms,
        }
    }
}

/// This device's settings and its latest sample.
pub(super) struct DesktopActivityStatus {
    path: PathBuf,
    stored: Mutex<ActivitySettings>,
    runtime: Mutex<ActivityRuntime>,
}

#[derive(Default)]
struct ActivityRuntime {
    detected: Option<DetectedActivity>,
    checked_at_ms: Option<u64>,
}

impl DesktopActivityStatus {
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(ACTIVITY_SETTINGS_FILE);
        let stored = match read_settings_file::<ActivitySettings>(&path) {
            Ok(Some(settings)) => settings.sanitized(),
            Ok(None) => ActivitySettings::default(),
            Err(error) => {
                eprintln!("Hub desktop activity settings unreadable, activity off: {error}");
                ActivitySettings::default()
            }
        };
        Self {
            path,
            stored: Mutex::new(stored),
            runtime: Mutex::new(ActivityRuntime::default()),
        }
    }

    fn current(&self) -> ActivitySettings {
        self.stored
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    fn save(&self, settings: ActivitySettings) -> Result<ActivitySettings, DesktopStateError> {
        let settings = settings.sanitized();
        let mut stored = self
            .stored
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Err(error) = write_settings_file(&self.path, &settings) {
            eprintln!("Hub desktop activity settings were not saved: {error}");
            // Turning it off still applies for this run; turning it on needs
            // the write, since the next start would otherwise silently share.
            let applied = ActivitySettings {
                enabled: stored.enabled && settings.enabled,
                ..settings
            };
            *stored = applied;
            return Err(DesktopStateError::ActivitySettingsUnavailable);
        }
        *stored = settings.clone();
        Ok(settings)
    }

    fn view(&self) -> ActivityStatusView {
        let settings = self.current();
        let runtime = self
            .runtime
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        ActivityStatusView {
            enabled: settings.enabled,
            activity: shareable_activity(&settings, runtime.detected.as_ref())
                .as_ref()
                .map(ActivityView::of),
            checked_at_ms: runtime.checked_at_ms,
        }
    }

    fn set_detected(&self, detected: Option<DetectedActivity>, checked_at_ms: u64) {
        let mut runtime = self
            .runtime
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        runtime.detected = detected;
        runtime.checked_at_ms = Some(checked_at_ms);
    }

    pub(super) fn clear(&self) {
        let mut runtime = self
            .runtime
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        runtime.detected = None;
        runtime.checked_at_ms = None;
    }

    fn previous(&self) -> Option<DetectedActivity> {
        self.runtime
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .detected
            .clone()
    }
}

impl DesktopState {
    pub fn activity_settings(&self) -> ActivitySettings {
        self.activity_status.current()
    }

    /// What others would see from the latest local sample, for Settings'
    /// live preview.
    pub fn activity_status_view(&self) -> ActivityStatusView {
        self.activity_status.view()
    }

    pub async fn set_activity_settings(
        &self,
        settings: ActivitySettings,
    ) -> Result<ActivitySettings, DesktopStateError> {
        let _operation = self.operations.write().await;
        let saved = match self.activity_status.save(settings) {
            Ok(saved) => saved,
            Err(error) => {
                // Whatever a failed save left here, the safe part applies:
                // nothing keeps being shared when it cannot be remembered.
                self.activity_status.clear();
                let current = self.activity_settings();
                let _ = self.apply_activity(None, &current);
                return Err(error);
            }
        };
        if !saved.enabled {
            self.activity_status.clear();
            self.apply_activity(None, &saved)?;
        } else {
            let view = self.activity_status.view();
            self.apply_viewed_activity(&view, &saved);
        }
        Ok(saved)
    }

    /// A membership or friendship change: recompute the friends-only
    /// audience now and clear or add the activity in each Space before its
    /// next state is announced. No process sample is taken.
    pub async fn refresh_activity_audience(&self) {
        let settings = self.activity_settings();
        if !settings.enabled {
            return;
        }
        let view = self.activity_status.view();
        self.apply_viewed_activity(&view, &settings);
    }

    /// One sample: read the process list and media session when enabled,
    /// match, keep the start time, and publish what others may see.
    pub async fn activity_tick(&self) -> Result<ActivityStatusView, DesktopStateError> {
        let settings = self.activity_settings();
        if !settings.enabled {
            self.activity_status.clear();
            self.apply_activity(None, &settings)?;
            return Ok(self.activity_status.view());
        }
        let sample = tokio::task::spawn_blocking(platform::sample)
            .await
            .map_err(|_| DesktopStateError::ActivityStatusUnavailable)?;
        let checked_at_ms = now_ms();
        let previous = self.activity_status.previous();
        let next = choose_activity(
            &sample.processes,
            sample.music.as_ref(),
            &settings,
            checked_at_ms,
        )
        .map(|detected| keep_started(previous.as_ref(), detected, checked_at_ms));
        self.activity_status.set_detected(next, checked_at_ms);
        let view = self.activity_status.view();
        self.apply_viewed_activity(&view, &settings);
        Ok(view)
    }

    /// The app stops, or the page goes away: no stale activity is left in a
    /// state peers may still hold.
    pub async fn activity_stop(&self) -> Result<(), DesktopStateError> {
        self.activity_status.clear();
        let settings = self.activity_settings();
        self.apply_activity(None, &settings)
    }

    fn apply_viewed_activity(&self, view: &ActivityStatusView, settings: &ActivitySettings) {
        let activity = view.activity.as_ref().and_then(|view| {
            PresenceActivity::from_display_name(
                match view.kind {
                    ActivityKind::Playing => PresenceActivity::PLAYING,
                    ActivityKind::Listening => PresenceActivity::LISTENING,
                    ActivityKind::Using => PresenceActivity::USING,
                },
                &view.name,
                view.started_at_ms,
            )
        });
        if let Err(error) = self.apply_activity(activity, settings) {
            tracing::debug!(?error, "activity status was not applied to presence");
        }
    }

    fn apply_activity(
        &self,
        activity: Option<PresenceActivity>,
        settings: &ActivitySettings,
    ) -> Result<(), DesktopStateError> {
        let audience = self.activity_audience(settings)?;
        self.app
            .scoped_rooms()
            .set_activity(activity, audience)
            .map_err(|error| {
                tracing::debug!(?error, "activity status was not applied to presence");
                DesktopStateError::ActivityStatusUnavailable
            })
    }

    fn activity_audience(
        &self,
        settings: &ActivitySettings,
    ) -> Result<ScopedActivityAudience, DesktopStateError> {
        match settings.share_with {
            ActivityShareWith::Everyone => Ok(ScopedActivityAudience::Everyone),
            ActivityShareWith::Spaces => {
                let mut rooms = BTreeSet::new();
                for id in &settings.space_ids {
                    if let Ok(room_id) = super::scoped_spaces::parse_scoped_room_id(id) {
                        rooms.insert(room_id);
                    }
                }
                Ok(ScopedActivityAudience::Rooms(rooms))
            }
            ActivityShareWith::Friends => {
                let friends = match self.accepted_friend_ids() {
                    Ok(Some(friends)) => friends,
                    // No readable contact list means no friends-only room:
                    // fail closed rather than sharing with a whole Space.
                    _ => return Ok(ScopedActivityAudience::Friends(BTreeSet::new())),
                };
                let known = self
                    .app
                    .store()
                    .room_scoped_known_rooms()
                    .map_err(|_| DesktopStateError::ActivityStatusUnavailable)?;
                let mut rooms = Vec::new();
                for room_id in known.into_iter().take(32) {
                    let Ok(members) = self.app.scoped_rooms().space_members(room_id) else {
                        continue;
                    };
                    rooms.push((
                        room_id,
                        members
                            .into_iter()
                            .map(|member| (member.account_id, member.is_local))
                            .collect(),
                    ));
                }
                Ok(ScopedActivityAudience::Friends(friends_only_rooms(
                    rooms, &friends,
                )))
            }
        }
    }

    fn accepted_friend_ids(
        &self,
    ) -> Result<Option<BTreeSet<hub_core::ids::AccountId>>, DesktopStateError> {
        let super::StartupAccount::Ready(identity) = self.ready_account()? else {
            return Ok(None);
        };
        let captured_at_ms = now_ms().min(hub_core::limits::MAX_JS_SAFE_INTEGER);
        let projection = self
            .app
            .project_ready_account(identity.account_id(), captured_at_ms)
            .map_err(|error| DesktopStateError::AccountProjection(Box::new(error)))?;
        Ok(Some(
            projection
                .account
                .contacts
                .iter()
                .filter(|contact| contact.state == hub_app::AccountContactState::Accepted)
                .map(|contact| contact.account_id)
                .collect(),
        ))
    }

    /// The bundled catalog, for Settings' hide list and add-app form.
    pub fn activity_catalog(&self) -> Vec<ActivityCatalogEntryView> {
        CATALOG
            .entries
            .iter()
            .map(|entry| ActivityCatalogEntryView {
                key: entry.id.clone(),
                name: entry.name.clone(),
                kind: entry.kind,
            })
            .collect()
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod platform {
    use super::MusicNow;

    pub(super) struct Sample {
        pub processes: Vec<String>,
        pub music: Option<MusicNow>,
    }

    pub(super) fn sample() -> Sample {
        Sample {
            processes: process_names(),
            music: now_playing(),
        }
    }

    #[cfg(target_os = "windows")]
    fn process_names() -> Vec<String> {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        };

        let mut names = Vec::new();
        // The process list is a local observation only; it is never stored,
        // logged or serialized.
        let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            return names;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).unwrap_or(0),
            ..Default::default()
        };
        if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
            loop {
                let length = entry
                    .szExeFile
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(entry.szExeFile.len());
                if length > 0 {
                    names.push(String::from_utf16_lossy(&entry.szExeFile[..length]));
                }
                if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                    break;
                }
            }
        }
        let _ = unsafe { CloseHandle(snapshot) };
        names
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn process_names() -> Vec<String> {
        let mut names = Vec::new();
        #[cfg(target_os = "linux")]
        {
            let Ok(entries) = std::fs::read_dir("/proc") else {
                return names;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                if !name.to_string_lossy().chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                let path = entry.path();
                let executable = std::fs::read_link(path.join("exe")).ok().and_then(|exe| {
                    exe.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                });
                if let Some(executable) = executable {
                    names.push(executable);
                } else if let Ok(comm) = std::fs::read_to_string(path.join("comm")) {
                    names.push(comm.trim().to_owned());
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            use objc2_app_kit::NSWorkspace;
            let workspace = NSWorkspace::sharedWorkspace();
            for app in workspace.runningApplications().iter() {
                if let Some(name) = app.localizedName() {
                    names.push(name.to_string());
                }
                if let Some(url) = app.executableURL()
                    && let Some(name) = url.lastPathComponent()
                {
                    names.push(name.to_string());
                }
            }
        }
        names
    }

    #[cfg(target_os = "windows")]
    fn now_playing() -> Option<MusicNow> {
        use windows::Media::Control::{
            GlobalSystemMediaTransportControlsSessionManager,
            GlobalSystemMediaTransportControlsSessionPlaybackStatus,
        };
        use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

        // A command may run on a thread without a WinRT apartment; a changed
        // mode is fine too, the manager is agile.
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .ok()?
            .join()
            .ok()?;
        let sessions = manager.GetSessions().ok()?;
        let mut found = Vec::new();
        for index in 0..sessions.Size().unwrap_or(0) {
            let Ok(session) = sessions.GetAt(index) else {
                continue;
            };
            // The source is checked before the media properties are read:
            // a browser tab's title never enters this device's activity.
            let source = session
                .SourceAppUserModelId()
                .map(|source| source.to_string())
                .unwrap_or_default();
            if !super::is_allowed_music_source(&source) {
                continue;
            }
            let playing = session
                .GetPlaybackInfo()
                .ok()
                .and_then(|info| info.PlaybackStatus().ok())
                == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
            if !playing {
                continue;
            }
            let Ok(operation) = session.TryGetMediaPropertiesAsync() else {
                continue;
            };
            let Ok(properties) = operation.join() else {
                continue;
            };
            let title = properties
                .Title()
                .map(|title| title.to_string())
                .unwrap_or_default();
            let position_ms = session
                .GetTimelineProperties()
                .ok()
                .and_then(|timeline| timeline.Position().ok())
                .map(|position| {
                    let ticks = position.Duration;
                    u64::try_from(ticks.max(0) / 10_000).unwrap_or(0)
                });
            found.push(MusicNow {
                title,
                source,
                position_ms,
            });
        }
        found.sort_by(|left, right| {
            (left.source.to_lowercase(), left.title.to_lowercase())
                .cmp(&(right.source.to_lowercase(), right.title.to_lowercase()))
        });
        found.into_iter().next()
    }

    #[cfg(target_os = "linux")]
    fn now_playing() -> Option<MusicNow> {
        use std::collections::HashMap;
        use zbus::blocking::{Connection, Proxy};
        use zbus::zvariant::OwnedValue;

        let connection = Connection::session().ok()?;
        let names: Vec<String> = connection
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "ListNames",
                &(),
            )
            .ok()?
            .body()
            .deserialize()
            .ok()?;
        let mut players: Vec<String> = names
            .into_iter()
            .filter(|name| name.starts_with("org.mpris.MediaPlayer2."))
            .filter(|name| super::is_allowed_music_source(name))
            .collect();
        players.sort();
        for name in players {
            let Ok(proxy) = Proxy::new(
                &connection,
                name.as_str(),
                "/org/mpris/MediaPlayer2",
                "org.mpris.MediaPlayer2.Player",
            ) else {
                continue;
            };
            let Ok(status) = proxy.get_property::<String>("PlaybackStatus") else {
                continue;
            };
            if status != "Playing" {
                continue;
            }
            let Ok(metadata) = proxy.get_property::<HashMap<String, OwnedValue>>("Metadata") else {
                continue;
            };
            let title = metadata
                .get("xesam:title")
                .and_then(|value| String::try_from(value.clone()).ok())
                .unwrap_or_default();
            let position_ms = proxy
                .get_property::<i64>("Position")
                .ok()
                .and_then(|position| u64::try_from(position / 1_000).ok());
            // The proxy borrows the bus name until it drops, so the result takes a copy.
            return Some(MusicNow {
                title,
                source: name.clone(),
                position_ms,
            });
        }
        None
    }

    #[cfg(target_os = "macos")]
    fn now_playing() -> Option<MusicNow> {
        // Reading another app's Now Playing information is not a public
        // macOS API (MediaRemote is private); music is skipped there.
        None
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    fn process_names() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
mod platform {
    use super::MusicNow;

    pub(super) struct Sample {
        pub processes: Vec<String>,
        pub music: Option<MusicNow>,
    }

    pub(super) fn sample() -> Sample {
        // Phones forbid process enumeration and music-session reads here;
        // they still display what others share.
        Sample {
            processes: Vec::new(),
            music: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::limits::PRESENCE_ACTIVITY_LABEL_BYTES;

    fn settings() -> ActivitySettings {
        ActivitySettings {
            enabled: true,
            ..ActivitySettings::default()
        }
    }

    fn sample_activity(key: &str, name: &str, kind: ActivityKind) -> DetectedActivity {
        DetectedActivity {
            key: key.to_owned(),
            name: name.to_owned(),
            kind,
            started_at_ms: None,
        }
    }

    #[test]
    fn the_catalog_is_valid_and_unique() {
        assert!(CATALOG.entries.len() > 40);
        let mut ids = BTreeSet::new();
        for entry in &CATALOG.entries {
            assert!(ids.insert(entry.id.clone()), "duplicate id {}", entry.id);
            assert!(!entry.name.trim().is_empty());
            assert!(!entry.matches.is_empty(), "{} has no matches", entry.id);
            for key in &entry.matches {
                assert!(!normalize_name(key).is_empty());
            }
        }
    }

    #[test]
    fn matching_is_case_and_path_insensitive_and_deterministic() {
        let found = choose_activity(
            &[
                "C:\\Program Files\\Example\\CS2.EXE".to_owned(),
                "explorer.exe".to_owned(),
                "code".to_owned(),
            ],
            None,
            &settings(),
            1_800_000_000_000,
        )
        .unwrap();
        assert_eq!(found.key, "game.cs2");
        assert_eq!(found.name, "Counter-Strike 2");
        assert_eq!(found.kind, ActivityKind::Playing);

        // Process enumeration order cannot elevate an app over a game.
        let found = choose_activity(
            &["code".to_owned(), "dota2".to_owned()],
            None,
            &settings(),
            1,
        )
        .unwrap();
        assert_eq!(found.key, "game.dota2");
    }

    #[test]
    fn a_hidden_app_is_skipped_and_the_next_match_wins() {
        let mut settings = settings();
        settings.hidden_apps = vec!["game.cs2".to_owned()];
        let found = choose_activity(
            &["cs2.exe".to_owned(), "dota2.exe".to_owned()],
            None,
            &settings,
            1,
        )
        .unwrap();
        assert_eq!(found.key, "game.dota2");

        settings.hidden_apps = vec!["game.cs2".to_owned(), "game.dota2".to_owned()];
        assert!(
            choose_activity(
                &["cs2.exe".to_owned(), "dota2.exe".to_owned()],
                None,
                &settings,
                1
            )
            .is_none()
        );
    }

    #[test]
    fn a_user_entry_matches_and_obeys_the_hide_list() {
        let mut settings = settings();
        settings.custom_apps = vec![CustomActivity {
            name: "My Game".to_owned(),
            kind: ActivityKind::Playing,
            executable: "MyGame.exe".to_owned(),
        }];
        let found = choose_activity(&["mygame".to_owned()], None, &settings, 5).unwrap();
        assert_eq!(found.key, "custom:mygame");
        assert_eq!(found.name, "My Game");

        settings.hidden_apps = vec!["custom:mygame".to_owned()];
        assert!(choose_activity(&["mygame".to_owned()], None, &settings, 5).is_none());
    }

    #[test]
    fn a_browser_requires_a_custom_entry() {
        let processes = ["Chrome.exe".to_owned()];
        let mut settings = settings();
        assert!(choose_activity(&processes, None, &settings, 1).is_none());
        settings.custom_apps.push(CustomActivity {
            name: "Chrome".to_owned(),
            kind: ActivityKind::Using,
            executable: "chrome".to_owned(),
        });
        let found = choose_activity(&processes, None, &settings, 1).unwrap();
        assert_eq!(found.key, "custom:chrome");
    }

    #[test]
    fn games_win_over_music_and_music_wins_over_apps() {
        let music = MusicNow {
            title: "Song".to_owned(),
            source: "Spotify.exe".to_owned(),
            position_ms: Some(90_000),
        };
        let mut settings = settings();
        settings.custom_apps = vec![
            CustomActivity {
                name: "Editor".to_owned(),
                kind: ActivityKind::Using,
                executable: "editor".to_owned(),
            },
            CustomActivity {
                name: "My Game".to_owned(),
                kind: ActivityKind::Playing,
                executable: "mygame".to_owned(),
            },
        ];
        let processes = ["editor", "code", "mygame", "cs2.exe"].map(str::to_owned);
        let now = 1_800_000_000_000;
        let pick = |settings: &ActivitySettings| {
            choose_activity(&processes, Some(&music), settings, now).unwrap()
        };
        assert_eq!(pick(&settings).key, "game.cs2");
        settings.hidden_apps.push("game.cs2".to_owned());
        assert_eq!(pick(&settings).key, "custom:mygame");
        settings.hidden_apps.push("custom:mygame".to_owned());
        let found = pick(&settings);
        assert_eq!(found.kind, ActivityKind::Listening);
        assert_eq!(found.name, "Song");
        assert_eq!(found.started_at_ms, Some(now - 90_000));

        let blank = MusicNow {
            title: " ".to_owned(),
            ..music.clone()
        };
        assert_eq!(
            choose_activity(&processes, Some(&blank), &settings, now)
                .unwrap()
                .key,
            "app.vscode"
        );
        settings.share_music = false;
        assert_eq!(pick(&settings).key, "app.vscode");
        settings.hidden_apps.push("app.vscode".to_owned());
        assert_eq!(pick(&settings).key, "custom:editor");
    }

    #[test]
    fn a_non_friend_joining_a_space_removes_it_from_the_friends_audience() {
        let local = AccountId::from_bytes([1; 32]);
        let friend = AccountId::from_bytes([2; 32]);
        let stranger = AccountId::from_bytes([3; 32]);
        let room = RoomId::from_bytes([4; 32]);
        let friends = BTreeSet::from([friend]);
        let before = friends_only_rooms([(room, vec![(local, true), (friend, false)])], &friends);
        assert_eq!(before, BTreeSet::from([room]));
        let after = friends_only_rooms(
            [(
                room,
                vec![(local, true), (friend, false), (stranger, false)],
            )],
            &friends,
        );
        assert!(after.is_empty(), "a non-friend never gets the activity");
    }

    #[test]
    fn the_default_audience_is_friends() {
        assert_eq!(
            ActivitySettings::default().share_with,
            ActivityShareWith::Friends
        );
    }

    #[test]
    fn only_allow_listed_players_share_music() {
        let edge = MusicNow {
            title: "A private video title".to_owned(),
            source: "MSEdge".to_owned(),
            position_ms: Some(1_000),
        };
        assert!(
            choose_activity(&[], Some(&edge), &settings(), 1).is_none(),
            "an Edge session must never share its title"
        );
        assert!(
            shareable_activity(
                &settings(),
                choose_activity(&[], Some(&edge), &settings(), 1).as_ref()
            )
            .is_none()
        );

        let chromium = MusicNow {
            title: "A browser tab".to_owned(),
            source: "org.mpris.MediaPlayer2.chromium.instance42".to_owned(),
            position_ms: Some(1_000),
        };
        assert!(choose_activity(&[], Some(&chromium), &settings(), 1).is_none());

        for source in [
            "Spotify.exe",
            "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify",
            "AppleInc.AppleMusicWin_nzyj5cx40ttqa!App",
            "foobar2000.exe",
            "C:\\Program Files\\foobar2000\\foobar2000.exe",
            "MusicBee.exe",
            "winamp.exe",
            "AIMP.exe",
            "TIDAL.exe",
            "Deezer.exe",
            "org.mpris.MediaPlayer2.spotify",
            "org.mpris.MediaPlayer2.spotify.instance1234",
            "Amazon.comServicesLLC.AmazonMusic_abc!App",
        ] {
            let music = MusicNow {
                title: "Song".to_owned(),
                source: source.to_owned(),
                position_ms: Some(1_000),
            };
            let found = choose_activity(&[], Some(&music), &settings(), 1)
                .unwrap_or_else(|| panic!("{source} must be an allowed music source"));
            assert_eq!(found.kind, ActivityKind::Listening);
            assert_eq!(found.name, "Song");
        }
    }

    /// Players of arbitrary files or videos are not music sources, and a
    /// known ID only counts exactly, never as a substring of another.
    #[test]
    fn only_exact_known_player_ids_are_music_sources() {
        for source in [
            "org.mpris.MediaPlayer2.vlc",
            "VLC.exe",
            "com.github.th-ch.youtube-music",
            "app.ytmdesktop.ytmdesktop",
            "YouTube Music.exe",
            "notspotify.exe",
            "spotify.exe.evil",
            "org.mpris.MediaPlayer2.spotifyd",
            "org.mpris.MediaPlayer2.chromium.spotify",
            "Evil.SpotifyAB.SpotifyMusic_x!App",
            "SpotifyAB.SpotifyMusicPlus_zpdnekdrzrea0!Spotify",
            "",
        ] {
            assert!(
                !is_allowed_music_source(source),
                "{source} must not be a music source"
            );
        }
    }

    #[test]
    fn a_track_change_resets_the_start_time() {
        let first = MusicNow {
            title: "First song".to_owned(),
            source: "Spotify.exe".to_owned(),
            position_ms: Some(90_000),
        };
        let second = MusicNow {
            title: "Second song".to_owned(),
            source: "Spotify.exe".to_owned(),
            position_ms: Some(1_000),
        };
        let detected = choose_activity(&[], Some(&first), &settings(), 1_800_000_000_000).unwrap();
        let kept = keep_started(None, detected.clone(), 1_800_000_000_000);
        let changed = choose_activity(&[], Some(&second), &settings(), 1_800_000_030_000).unwrap();
        assert_ne!(kept.key, changed.key, "the title is part of the key");
        let reset = keep_started(Some(&kept), changed, 1_800_000_030_000);
        assert_eq!(reset.started_at_ms, Some(1_800_000_030_000 - 1_000));
    }

    #[test]
    fn a_url_or_bidi_label_is_stripped_before_sharing() {
        let detected = sample_activity(
            "game.cs2",
            "Counter-Strike 2\u{202E} https://example.com/private",
            ActivityKind::Playing,
        );
        let activity = shareable_activity(&settings(), Some(&detected)).unwrap();
        assert_eq!(activity.label.as_str(), "Counter-Strike 2");

        let only_url = sample_activity("game.cs2", "https://example.com", ActivityKind::Playing);
        assert!(shareable_activity(&settings(), Some(&only_url)).is_none());
    }

    #[test]
    fn privacy_off_sends_nothing_and_the_hide_list_and_music_switch_filter() {
        let detected = sample_activity("game.cs2", "Counter-Strike 2", ActivityKind::Playing);
        let mut off = settings();
        off.enabled = false;
        assert!(shareable_activity(&off, Some(&detected)).is_none());

        let mut hidden = settings();
        hidden.hidden_apps = vec!["game.cs2".to_owned()];
        assert!(shareable_activity(&hidden, Some(&detected)).is_none());

        let listening = sample_activity("music:spotify", "Song", ActivityKind::Listening);
        let mut music_off = settings();
        music_off.share_music = false;
        assert!(shareable_activity(&music_off, Some(&listening)).is_none());
        assert!(shareable_activity(&music_off, Some(&detected)).is_some());
    }

    #[test]
    fn the_shared_label_is_bounded_and_starts_are_kept() {
        let long = "x".repeat(PRESENCE_ACTIVITY_LABEL_BYTES + 40);
        let detected = sample_activity("game.cs2", &long, ActivityKind::Playing);
        let activity = shareable_activity(&settings(), Some(&detected)).unwrap();
        assert_eq!(activity.label.len(), PRESENCE_ACTIVITY_LABEL_BYTES);

        let first = keep_started(None, detected.clone(), 100);
        assert_eq!(first.started_at_ms, Some(100));
        let later = keep_started(Some(&first), detected.clone(), 900);
        assert_eq!(later.started_at_ms, Some(100));
        let other = keep_started(
            Some(&first),
            sample_activity("game.dota2", "Dota 2", ActivityKind::Playing),
            900,
        );
        assert_eq!(other.started_at_ms, Some(900));
    }

    #[test]
    fn settings_are_repaired_within_their_labels_and_bounds() {
        let mut settings = ActivitySettings {
            enabled: true,
            hidden_apps: vec![
                " game.cs2 ".to_owned(),
                "game.cs2".to_owned(),
                String::new(),
            ],
            custom_apps: vec![
                CustomActivity {
                    name: " Game ".to_owned(),
                    kind: ActivityKind::Playing,
                    executable: "mygame.exe".to_owned(),
                },
                CustomActivity {
                    name: "Dupe".to_owned(),
                    kind: ActivityKind::Using,
                    executable: "MYGAME".to_owned(),
                },
                CustomActivity {
                    name: "x".repeat(MAX_ACTIVITY_CUSTOM_NAME_BYTES + 1),
                    kind: ActivityKind::Using,
                    executable: "long".to_owned(),
                },
            ],
            ..ActivitySettings::default()
        };
        settings.space_ids = (0..MAX_ACTIVITY_SPACES + 10)
            .map(|index| format!("{index:064x}"))
            .collect();
        let sanitized = settings.sanitized();
        assert_eq!(sanitized.hidden_apps, vec!["game.cs2"]);
        assert_eq!(sanitized.custom_apps.len(), 1);
        assert_eq!(sanitized.custom_apps[0].name, "Game");
        assert_eq!(sanitized.space_ids.len(), MAX_ACTIVITY_SPACES);
    }
}
