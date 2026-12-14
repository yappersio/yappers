//! Soundboard S4: how sounds play on this machine and the account's favourite
//! sounds (2026-11-18 design, sections 2.6 and 6.5).
//!
//! ## Settings
//!
//! A master mute and gain, and per person a mute and gain for their sounds
//! only, apart from their voice volume. They persist as the `soundboard`
//! object of `voice-settings.json`, written with the rest of the voice
//! settings; a missing field is its default (unmuted, 100 %). Gains are
//! clamped to `0..=200` percent, a person is named by their account id, and a
//! person left at the default is not kept. Every voice media plays by them
//! (`media_hub.rs`), from its start and at every change.
//!
//! ## Favourites
//!
//! A list of sounds, default or a Space's, in the account's own order, kept in
//! `soundboard-favourites.json` beside the voice settings. The list holds each
//! sound once and has no cap: it is the user's own (rule 8).

use hub_core::sync::LockExt;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Mutex,
};

use hub_app::{MAX_PEER_GAIN_PERCENT, PeerVolume};
use hub_core::ids::AccountId;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::soundboard_pack::is_default_sound;

use super::super::scoped_spaces::{
    ScopedErrorKind, parse_scoped_operation_id, parse_scoped_room_id, scoped_invalid_input,
};
use super::super::settings_file::{read_settings_file, write_settings_file};
use super::super::{DesktopState, DesktopStateError, parse_account_id};
use super::DesktopVoice;
use super::soundboard_play::{PLAYED_EVENTS, SoundboardPlayedEvent};

/// Where the favourites persist, in the data directory.
pub(in super::super) const SOUNDBOARD_FAVOURITES_FILE: &str = "soundboard-favourites.json";

/// A gain nothing changed: the sound's own level.
const DEFAULT_GAIN_PERCENT: u16 = 100;

/// One person's soundboard setting: their sounds' mute and gain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SoundboardPeerSetting {
    muted: bool,
    gain_percent: u16,
}

impl Default for SoundboardPeerSetting {
    fn default() -> Self {
        Self {
            muted: false,
            gain_percent: DEFAULT_GAIN_PERCENT,
        }
    }
}

/// The soundboard's settings, as `voice-settings.json` holds them and the UI
/// reads and writes them (see the module doc).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SoundboardSettings {
    muted: bool,
    gain_percent: u16,
    /// By the person's account id.
    peers: BTreeMap<String, SoundboardPeerSetting>,
}

impl Default for SoundboardSettings {
    fn default() -> Self {
        Self {
            muted: false,
            gain_percent: DEFAULT_GAIN_PERCENT,
            peers: BTreeMap::new(),
        }
    }
}

impl SoundboardSettings {
    /// The gains clamped to `0..=200`, and a person kept only under an
    /// account id and while they differ from the default.
    pub(super) fn normalised(mut self) -> Self {
        self.gain_percent = self.gain_percent.min(MAX_PEER_GAIN_PERCENT);
        self.peers.retain(|account_id, setting| {
            setting.gain_percent = setting.gain_percent.min(MAX_PEER_GAIN_PERCENT);
            parse_account_id(account_id).is_ok() && *setting != SoundboardPeerSetting::default()
        });
        self
    }

    /// The master volume and each person's, as a voice media plays them.
    pub(super) fn volumes(&self) -> (PeerVolume, BTreeMap<AccountId, PeerVolume>) {
        let volume = |muted, gain_percent| PeerVolume {
            gain_percent,
            muted,
        };
        let peers = self
            .peers
            .iter()
            .filter_map(|(account_id, setting)| {
                let account_id = parse_account_id(account_id).ok()?;
                Some((account_id, volume(setting.muted, setting.gain_percent)))
            })
            .collect();
        (volume(self.muted, self.gain_percent), peers)
    }

    /// Refuses a person not named by an account id (`invalid_account_id`).
    fn check_peers(&self) -> Result<(), DesktopStateError> {
        self.peers
            .keys()
            .try_for_each(|account_id| parse_account_id(account_id).map(drop))
    }
}

/// A sound a favourite or a play names: one of the default pack's, a
/// Space's, or one of a person's own library ("My sounds"), by its clip.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SoundRefDto {
    Default {
        id: u16,
    },
    #[serde(rename_all = "camelCase")]
    Space {
        space_id: String,
        sound_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Personal {
        owner_account_id: String,
        clip_hash: String,
    },
}

impl SoundRefDto {
    /// A default id of the pack, or a Space and sound id in their canonical
    /// hex.
    pub(super) fn is_valid(&self) -> bool {
        match self {
            Self::Default { id } => is_default_sound(*id),
            Self::Space { space_id, sound_id } => {
                parse_scoped_room_id(space_id).is_ok()
                    && parse_scoped_operation_id(sound_id).is_ok()
            }
            Self::Personal {
                owner_account_id,
                clip_hash,
            } => {
                parse_account_id(owner_account_id).is_ok()
                    && super::super::personal_sounds::parse_clip_hash(clip_hash).is_ok()
            }
        }
    }
}

/// `favourites` with each sound once, in the order each first appears.
fn deduplicated(favourites: Vec<SoundRefDto>) -> Vec<SoundRefDto> {
    let mut seen = HashSet::with_capacity(favourites.len());
    favourites
        .into_iter()
        .filter(|favourite| seen.insert(favourite.clone()))
        .collect()
}

/// Of stored `favourites`, the valid sounds, each once.
fn stored_favourites(favourites: Vec<SoundRefDto>) -> Vec<SoundRefDto> {
    deduplicated(
        favourites
            .into_iter()
            .filter(SoundRefDto::is_valid)
            .collect(),
    )
}

/// The favourites `path` holds; a file that does not read is an empty list.
fn read_favourites(path: &Path) -> Vec<SoundRefDto> {
    stored_favourites(read_settings_file(path).ok().flatten().unwrap_or_default())
}

/// The soundboard's settings and favourites, held by `super::DesktopVoice`.
pub(super) struct DesktopSoundboard {
    settings: Mutex<SoundboardSettings>,
    favourites_path: PathBuf,
    favourites: Mutex<Vec<SoundRefDto>>,
    /// Every play this device sends or hears, in any call.
    played: broadcast::Sender<SoundboardPlayedEvent>,
}

impl DesktopSoundboard {
    /// The soundboard with `settings`, read with the voice settings, and the
    /// favourites read back from `data_dir`.
    pub(super) fn open(data_dir: &Path, settings: SoundboardSettings) -> Self {
        let favourites_path = data_dir.join(SOUNDBOARD_FAVOURITES_FILE);
        let favourites = read_favourites(&favourites_path);
        Self {
            settings: Mutex::new(settings.normalised()),
            favourites_path,
            favourites: Mutex::new(favourites),
            played: broadcast::channel(PLAYED_EVENTS).0,
        }
    }

    /// Where every call's plays go, for the desktop's `soundboard-played`
    /// event.
    pub(super) fn played(&self) -> broadcast::Sender<SoundboardPlayedEvent> {
        self.played.clone()
    }

    pub(super) fn settings(&self) -> SoundboardSettings {
        self.settings.lock_unpoisoned().clone()
    }

    /// Replaces the settings, answering the ones before.
    pub(super) fn replace_settings(&self, settings: SoundboardSettings) -> SoundboardSettings {
        std::mem::replace(&mut *self.settings.lock_unpoisoned(), settings)
    }

    fn favourites(&self) -> Vec<SoundRefDto> {
        self.favourites.lock_unpoisoned().clone()
    }

    /// Writes `favourites` and keeps them once written.
    fn set_favourites(&self, favourites: Vec<SoundRefDto>) -> std::io::Result<()> {
        let mut kept = self.favourites.lock_unpoisoned();
        write_settings_file(&self.favourites_path, &favourites)?;
        *kept = favourites;
        Ok(())
    }

    /// Imports a salvaged favourites file through the same reader and
    /// writer; whether it did.
    pub(super) fn import_favourites_salvaged(&self, from: &Path) -> bool {
        let Ok(Some(favourites)) = read_settings_file(from) else {
            return false;
        };
        self.set_favourites(stored_favourites(favourites)).is_ok()
    }
}

impl DesktopVoice {
    /// Plays every voice media, now and later, by the soundboard's settings.
    pub(super) fn apply_soundboard(&self) {
        let (master, peers) = self.soundboard.settings().volumes();
        self.media_hub.set_soundboard(master, peers);
    }
}

impl DesktopState {
    /// The soundboard's settings on this machine.
    pub fn soundboard_settings(&self) -> SoundboardSettings {
        self.voice.soundboard.settings()
    }

    /// Replaces the soundboard's settings and persists them with the voice
    /// settings; answers them as kept, gains clamped and people left at the
    /// default dropped. Refused `invalid_account_id` for a person not named
    /// by an account id; a setting that could not be saved changes nothing
    /// (`scoped_storage_unavailable`).
    pub async fn soundboard_set_settings(
        &self,
        settings: SoundboardSettings,
    ) -> Result<SoundboardSettings, DesktopStateError> {
        settings.check_peers()?;
        let settings = settings.normalised();
        let media = self.voice.media.lock().await;
        let previous = self.voice.soundboard.replace_settings(settings.clone());
        if let Err(error) = self
            .voice
            .save(&media.devices, self.voice.gate.push_to_talk())
        {
            self.voice.soundboard.replace_settings(previous);
            return Err(error);
        }
        self.voice.apply_soundboard();
        Ok(settings)
    }

    /// The account's favourite sounds, in its own order.
    pub fn soundboard_favourites(&self) -> Vec<SoundRefDto> {
        self.voice.soundboard.favourites()
    }

    /// Replaces the favourite sounds, each kept once in the order it first
    /// appears, and answers them. Refused `scoped_invalid_input` for a
    /// default id outside the pack or an id not in canonical hex, and
    /// `scoped_storage_unavailable` when they could not be saved (nothing
    /// changes then).
    pub fn soundboard_set_favourites(
        &self,
        favourites: Vec<SoundRefDto>,
    ) -> Result<Vec<SoundRefDto>, DesktopStateError> {
        if !favourites.iter().all(SoundRefDto::is_valid) {
            return Err(scoped_invalid_input());
        }
        let favourites = deduplicated(favourites);
        self.voice
            .soundboard
            .set_favourites(favourites.clone())
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        Ok(favourites)
    }
}

#[cfg(test)]
mod tests {
    use super::super::VoiceSettings;
    use super::*;

    const ACCOUNT: &str = "ab";

    fn account(byte: &str) -> String {
        byte.repeat(32)
    }

    fn peer(muted: bool, gain_percent: u16) -> SoundboardPeerSetting {
        SoundboardPeerSetting {
            muted,
            gain_percent,
        }
    }

    fn space_sound(space: &str, sound: &str) -> SoundRefDto {
        SoundRefDto::Space {
            space_id: space.repeat(32),
            sound_id: sound.repeat(32),
        }
    }

    #[test]
    fn soundboard_settings_round_trip_through_the_voice_settings_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("voice-settings.json");
        let soundboard = SoundboardSettings {
            muted: true,
            gain_percent: 150,
            peers: BTreeMap::from([(account(ACCOUNT), peer(true, 40))]),
        };
        let settings = VoiceSettings {
            soundboard: soundboard.clone(),
            ..VoiceSettings::default()
        };
        write_settings_file(&path, &settings).unwrap();
        let read: VoiceSettings = read_settings_file(&path).unwrap().unwrap();
        assert_eq!(read.soundboard, soundboard);

        let json = serde_json::to_value(&soundboard).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "muted": true,
                "gainPercent": 150,
                "peers": { account(ACCOUNT): { "muted": true, "gainPercent": 40 } },
            })
        );
    }

    #[test]
    fn soundboard_settings_missing_fields_are_the_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("voice-settings.json");
        std::fs::write(&path, r#"{"version":1,"value":{"pushToTalk":true}}"#).unwrap();
        let read: VoiceSettings = read_settings_file(&path).unwrap().unwrap();
        assert!(read.push_to_talk);
        assert_eq!(read.soundboard, SoundboardSettings::default());

        let partial: SoundboardSettings = serde_json::from_value(serde_json::json!({
            "muted": true,
            "peers": { account(ACCOUNT): { "muted": true } },
        }))
        .unwrap();
        assert!(partial.muted);
        assert_eq!(partial.gain_percent, 100);
        assert_eq!(partial.peers[&account(ACCOUNT)], peer(true, 100));
    }

    #[test]
    fn soundboard_settings_clamp_gains_and_drop_defaults_and_unknown_people() {
        let settings = SoundboardSettings {
            muted: false,
            gain_percent: 500,
            peers: BTreeMap::from([
                (account("01"), peer(false, 300)),
                (account("02"), peer(false, 100)),
                (account("03"), peer(true, 100)),
                ("not an account".to_owned(), peer(true, 50)),
            ]),
        }
        .normalised();
        assert_eq!(settings.gain_percent, 200);
        assert_eq!(
            settings.peers,
            BTreeMap::from([
                (account("01"), peer(false, 200)),
                (account("03"), peer(true, 100)),
            ])
        );

        let unknown = SoundboardSettings {
            peers: BTreeMap::from([(account("AB"), peer(true, 50))]),
            ..SoundboardSettings::default()
        };
        assert!(matches!(
            unknown.check_peers(),
            Err(DesktopStateError::InvalidAccountId)
        ));
        assert!(settings.check_peers().is_ok());
    }

    #[test]
    fn soundboard_settings_become_the_media_volumes() {
        let settings = SoundboardSettings {
            muted: true,
            gain_percent: 80,
            peers: BTreeMap::from([(account("01"), peer(false, 150))]),
        };
        let (master, peers) = settings.volumes();
        assert_eq!(
            master,
            PeerVolume {
                gain_percent: 80,
                muted: true,
            }
        );
        assert_eq!(
            peers,
            BTreeMap::from([(
                AccountId::from_bytes([1; 32]),
                PeerVolume {
                    gain_percent: 150,
                    muted: false,
                },
            )])
        );
    }

    #[test]
    fn soundboard_favourites_are_deduplicated_and_persist() {
        let directory = tempfile::tempdir().unwrap();
        let soundboard = DesktopSoundboard::open(directory.path(), SoundboardSettings::default());
        assert!(soundboard.favourites().is_empty());

        let favourites = deduplicated(vec![
            SoundRefDto::Default { id: 3 },
            space_sound("01", "02"),
            SoundRefDto::Default { id: 1 },
            SoundRefDto::Default { id: 3 },
            space_sound("01", "02"),
            space_sound("01", "03"),
        ]);
        assert_eq!(
            favourites,
            vec![
                SoundRefDto::Default { id: 3 },
                space_sound("01", "02"),
                SoundRefDto::Default { id: 1 },
                space_sound("01", "03"),
            ]
        );
        soundboard.set_favourites(favourites.clone()).unwrap();
        let reopened = DesktopSoundboard::open(directory.path(), SoundboardSettings::default());
        assert_eq!(reopened.favourites(), favourites);

        assert_eq!(
            serde_json::to_value(&favourites[..2]).unwrap(),
            serde_json::json!([
                { "kind": "default", "id": 3 },
                { "kind": "space", "spaceId": "01".repeat(32), "soundId": "02".repeat(32) },
            ])
        );
    }

    #[test]
    fn soundboard_favourites_name_only_real_sounds() {
        assert!(SoundRefDto::Default { id: 14 }.is_valid());
        assert!(!SoundRefDto::Default { id: 0 }.is_valid());
        assert!(!SoundRefDto::Default { id: 15 }.is_valid());
        assert!(space_sound("0a", "0b").is_valid());
        assert!(!space_sound("0A", "0b").is_valid());
        assert!(
            !SoundRefDto::Space {
                space_id: "01".repeat(31),
                sound_id: "02".repeat(32),
            }
            .is_valid()
        );
    }
}
