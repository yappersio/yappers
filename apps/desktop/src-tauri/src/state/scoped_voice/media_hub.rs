//! The voice medias in use on this machine and what they all share (test
//! round 1, T12 and T17): how the capture chain is tuned, and how loud each
//! person plays. A Space voice channel's media and a DM call's are the same
//! to it: [`MediaHub::bind`] hands every new media the current tuning and
//! every person's volume, and a later change reaches every media that still
//! runs, so a person's volume applies again whenever their link comes up.
//!
//! ## Volumes
//!
//! A volume belongs to an account, on this machine only: `0` to `200` percent
//! of the person's own level and a local mute. They persist in
//! `voice-peer-volumes.json` in the data directory, written durably
//! (`settings_file.rs`); a file that does not read or parse is logged and
//! starts empty, and an entry that names no account or a gain beyond the
//! range is dropped. Only volumes that differ from the default are kept, at
//! most [`MAX_PEER_VOLUMES`]. A change may apply without being saved -- while
//! a slider is dragged -- and is saved once it settles.
//!
//! ## Soundboard
//!
//! The soundboard's master volume and each person's sound volume
//! (`soundboard.rs`, which keeps them) reach every media the same way, apart
//! from the voice volumes.

use hub_core::sync::LockExt;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use hub_app::{MAX_PEER_GAIN_PERCENT, PeerVolume, VoiceMediaSettings, VoiceTuning};
use hub_core::ids::AccountId;
use serde::{Deserialize, Serialize};

use super::super::settings_file::{read_sealed_settings_file, write_sealed_settings_file};
use super::super::{encode_id, parse_account_id};

/// Where the volumes persist, in the data directory.
const PEER_VOLUMES_FILE: &str = "voice-peer-volumes.json";

/// The most volumes kept: people whose volume differs from the default.
pub(super) const MAX_PEER_VOLUMES: usize = 1_000;

/// One person's volume as `voice-peer-volumes.json` holds it.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredVolume {
    gain_percent: u16,
    muted: bool,
}

/// The file itself: volumes by the account's hex id.
/// Deliberately tolerant: a missing field is its default and an unknown key is ignored, so
/// adding a setting never resets the others.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct StoredVolumes {
    volumes: BTreeMap<String, StoredVolume>,
}

/// Why a volume could not be set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VolumeError {
    /// [`MAX_PEER_VOLUMES`] other people have a volume already.
    Full,
    /// The volume applies now but could not be saved.
    NotSaved,
}

/// The medias and what they share (see the module doc).
pub(super) struct MediaHub {
    path: PathBuf,
    state: Mutex<HubState>,
}

struct HubState {
    tuning: VoiceTuning,
    /// The person lets the echo canceller hear the whole system's sound.
    system_echo: bool,
    volumes: BTreeMap<AccountId, PeerVolume>,
    soundboard_master: PeerVolume,
    soundboard_peers: BTreeMap<AccountId, PeerVolume>,
    /// The medias bound so far that have not been found stopped.
    bound: Vec<VoiceMediaSettings>,
}

/// The volumes a stored file holds, keeping the same bounds the open applies.
fn parse_stored_volumes(stored: StoredVolumes) -> BTreeMap<AccountId, PeerVolume> {
    stored
        .volumes
        .into_iter()
        .filter_map(|(account_id, stored)| {
            let volume = PeerVolume {
                gain_percent: stored.gain_percent,
                muted: stored.muted,
            };
            if stored.gain_percent > MAX_PEER_GAIN_PERCENT || volume == PeerVolume::default() {
                return None;
            }
            let account = parse_account_id(&account_id).ok()?;
            Some((account, volume))
        })
        .take(MAX_PEER_VOLUMES)
        .collect()
}

/// Gives `media` the soundboard's volumes `state` holds.
fn apply_soundboard(state: &HubState, media: &VoiceMediaSettings) {
    media.set_soundboard_master(state.soundboard_master);
    media.set_soundboard_peer_volumes(
        state
            .soundboard_peers
            .iter()
            .map(|(account, volume)| (*account, *volume)),
    );
}

impl MediaHub {
    /// A hub over `data_dir`'s saved volumes, tuning every media `tuning`
    /// until told otherwise.
    pub(super) fn open(data_dir: &Path, tuning: VoiceTuning) -> Self {
        let path = data_dir.join(PEER_VOLUMES_FILE);
        let stored = match read_sealed_settings_file::<StoredVolumes>(&path) {
            Ok(stored) => stored.unwrap_or_default(),
            Err(error) => {
                eprintln!("Hub desktop voice volumes unreadable, starting empty: {error}");
                StoredVolumes::default()
            }
        };
        let volumes = parse_stored_volumes(stored);
        Self {
            path,
            state: Mutex::new(HubState {
                tuning: tuning.clamped(),
                system_echo: false,
                volumes,
                soundboard_master: PeerVolume::default(),
                soundboard_peers: BTreeMap::new(),
                bound: Vec::new(),
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, HubState> {
        self.state.lock_unpoisoned()
    }

    /// Brings `media` under the hub: it is tuned and given every volume now,
    /// and follows every change from here on. Binding a media again changes
    /// nothing but its settings, brought up to date.
    pub(super) fn bind(&self, media: VoiceMediaSettings) {
        let mut state = self.state();
        state
            .bound
            .retain(|bound| !bound.is_stopped() && !bound.is_same_media(&media));
        media.set_tuning(state.tuning);
        media.set_system_echo(state.system_echo);
        media.set_peer_volumes(
            state
                .volumes
                .iter()
                .map(|(account, volume)| (*account, *volume)),
        );
        apply_soundboard(&state, &media);
        state.bound.push(media);
    }

    /// Plays every soundboard sound at `master` and each person's at their
    /// volume in `peers`, on every media that runs and every one bound later.
    pub(super) fn set_soundboard(
        &self,
        master: PeerVolume,
        peers: BTreeMap<AccountId, PeerVolume>,
    ) {
        let mut state = self.state();
        state.soundboard_master = master;
        state.soundboard_peers = peers;
        state.bound.retain(|bound| !bound.is_stopped());
        for media in &state.bound {
            apply_soundboard(&state, media);
        }
    }

    /// How every media is tuned.
    pub(super) fn tuning(&self) -> VoiceTuning {
        self.state().tuning
    }

    /// Tunes every media that runs, and every one bound later.
    pub(super) fn set_tuning(&self, tuning: VoiceTuning) {
        let mut state = self.state();
        state.tuning = tuning.clamped();
        state.bound.retain(|bound| !bound.is_stopped());
        for media in &state.bound {
            media.set_tuning(state.tuning);
        }
    }

    /// Whether the person lets the echo canceller hear the whole system's sound.
    pub(super) fn system_echo(&self) -> bool {
        self.state().system_echo
    }

    /// Lets every media that runs, and every one bound later, have it or not.
    pub(super) fn set_system_echo(&self, allowed: bool) {
        let mut state = self.state();
        state.system_echo = allowed;
        state.bound.retain(|bound| !bound.is_stopped());
        for media in &state.bound {
            media.set_system_echo(allowed);
        }
    }

    /// Imports a salvaged volumes file through the typed reader, refusing one whose entries do
    /// not all survive its bounds; writes through the one save path and updates every media.
    pub(super) fn import_salvaged(&self, from: &Path) -> bool {
        let Ok(Some(stored)) = read_sealed_settings_file::<StoredVolumes>(from) else {
            return false;
        };
        if stored.volumes.len() > MAX_PEER_VOLUMES {
            return false;
        }
        let expected = stored.volumes.len();
        let volumes = parse_stored_volumes(stored);
        if volumes.len() != expected {
            return false;
        }
        let file = StoredVolumes {
            volumes: volumes
                .iter()
                .map(|(account, volume)| {
                    (
                        encode_id(account.as_bytes()),
                        StoredVolume {
                            gain_percent: volume.gain_percent,
                            muted: volume.muted,
                        },
                    )
                })
                .collect(),
        };
        if write_sealed_settings_file(&self.path, &file).is_err() {
            return false;
        }
        let mut state = self.state();
        state.volumes = volumes;
        state.bound.retain(|bound| !bound.is_stopped());
        for media in &state.bound {
            media.set_peer_volumes(
                state
                    .volumes
                    .iter()
                    .map(|(account, volume)| (*account, *volume)),
            );
        }
        true
    }

    /// Every person whose volume differs from the default, by account.
    pub(super) fn volumes(&self) -> Vec<(AccountId, PeerVolume)> {
        self.state()
            .volumes
            .iter()
            .map(|(account, volume)| (*account, *volume))
            .collect()
    }

    /// Plays `account_id` at `volume` on every media that runs and every one
    /// bound later, and, with `save`, keeps it across restarts. Refused
    /// [`VolumeError::Full`] for one more person than [`MAX_PEER_VOLUMES`]
    /// hold; [`VolumeError::NotSaved`] when it plays but could not be saved.
    pub(super) fn set_volume(
        &self,
        account_id: AccountId,
        volume: PeerVolume,
        save: bool,
    ) -> Result<(), VolumeError> {
        let mut state = self.state();
        if volume == PeerVolume::default() {
            state.volumes.remove(&account_id);
        } else if state.volumes.contains_key(&account_id) || state.volumes.len() < MAX_PEER_VOLUMES
        {
            state.volumes.insert(account_id, volume);
        } else {
            return Err(VolumeError::Full);
        }
        state.bound.retain(|bound| !bound.is_stopped());
        for media in &state.bound {
            media.set_peer_volume(account_id, volume);
        }
        if !save {
            return Ok(());
        }
        let stored = StoredVolumes {
            volumes: state
                .volumes
                .iter()
                .map(|(account, volume)| {
                    (
                        encode_id(account.as_bytes()),
                        StoredVolume {
                            gain_percent: volume.gain_percent,
                            muted: volume.muted,
                        },
                    )
                })
                .collect(),
        };
        write_sealed_settings_file(&self.path, &stored).map_err(|error| {
            eprintln!("Hub desktop voice volumes were not saved: {error}");
            VolumeError::NotSaved
        })
    }

    /// The newest media that has not stopped: the call this device is in.
    pub(super) fn live_media(&self) -> Option<VoiceMediaSettings> {
        let mut state = self.state();
        state.bound.retain(|bound| !bound.is_stopped());
        state.bound.last().cloned()
    }
}

#[cfg(test)]
mod tests {
    use hub_app::live_audio_media_channel;

    use super::*;

    fn account(marker: u8) -> AccountId {
        AccountId::from_bytes([marker; 32])
    }

    fn muted() -> PeerVolume {
        PeerVolume {
            gain_percent: 100,
            muted: true,
        }
    }

    fn louder() -> PeerVolume {
        PeerVolume {
            gain_percent: 170,
            muted: false,
        }
    }

    fn tuned(gate_sensitivity: u8) -> VoiceTuning {
        VoiceTuning {
            ai_noise_suppression: true,
            gate_sensitivity,
        }
    }

    #[test]
    fn volumes_persist_across_a_restart_and_only_a_differing_one_is_kept() {
        let directory = tempfile::tempdir().unwrap();
        let hub = MediaHub::open(directory.path(), tuned(0));
        hub.set_volume(account(1), muted(), true).unwrap();
        hub.set_volume(account(2), louder(), true).unwrap();
        hub.set_volume(account(3), PeerVolume::default(), true)
            .unwrap();

        let stored =
            hub_store::data_key::read_document(directory.path(), PEER_VOLUMES_FILE).unwrap();
        let stored: serde_json::Value = serde_json::from_slice(&stored).unwrap();
        assert_eq!(
            stored,
            serde_json::json!({
                "version": 1,
                "value": {
                    "volumes": {
                        encode_id(account(1).as_bytes()): { "gainPercent": 100, "muted": true },
                        encode_id(account(2).as_bytes()): { "gainPercent": 170, "muted": false },
                    }
                }
            })
        );

        let reopened = MediaHub::open(directory.path(), tuned(0));
        assert_eq!(
            reopened.volumes(),
            vec![(account(1), muted()), (account(2), louder())]
        );

        reopened
            .set_volume(account(1), PeerVolume::default(), true)
            .unwrap();
        let again = MediaHub::open(directory.path(), tuned(0));
        assert_eq!(again.volumes(), vec![(account(2), louder())]);
    }

    #[test]
    fn a_volume_applies_without_being_saved_until_it_settles() {
        let directory = tempfile::tempdir().unwrap();
        let hub = MediaHub::open(directory.path(), tuned(0));
        let (handle, _io) = live_audio_media_channel();
        hub.bind(handle.settings());

        hub.set_volume(account(1), louder(), false).unwrap();
        assert_eq!(handle.settings().peer_volume(account(1)), louder());
        assert!(
            !directory.path().join(PEER_VOLUMES_FILE).exists(),
            "a volume being dragged is not written"
        );

        hub.set_volume(account(1), louder(), true).unwrap();
        assert!(directory.path().join(PEER_VOLUMES_FILE).exists());
    }

    #[test]
    fn a_media_bound_later_gets_every_volume_and_the_tuning_and_follows_changes() {
        let directory = tempfile::tempdir().unwrap();
        let hub = MediaHub::open(directory.path(), tuned(35));
        // Set before any media, or any link of the person, exists.
        hub.set_volume(account(1), muted(), false).unwrap();

        let (handle, _io) = live_audio_media_channel();
        hub.bind(handle.settings());
        let settings = handle.settings();
        assert_eq!(settings.peer_volume(account(1)), muted());
        assert_eq!(settings.tuning(), tuned(35));

        hub.set_tuning(tuned(80));
        hub.set_volume(account(2), louder(), false).unwrap();
        hub.set_volume(account(1), PeerVolume::default(), false)
            .unwrap();
        assert_eq!(settings.tuning(), tuned(80));
        assert_eq!(settings.peer_volume(account(2)), louder());
        assert_eq!(settings.peer_volume(account(1)), PeerVolume::default());

        // Bound again, as devices reopen on the same media: nothing doubles.
        hub.bind(handle.settings());
        assert!(hub.live_media().unwrap().is_same_media(&settings));
    }

    /// The system's sound is off for every call until the person turns it on; a running call and
    /// one bound later then have it, and lose it with the switch.
    #[test]
    fn the_system_sound_reaches_every_media_only_while_it_is_on() {
        let directory = tempfile::tempdir().unwrap();
        let hub = MediaHub::open(directory.path(), tuned(0));
        let (running, _io) = live_audio_media_channel();
        hub.bind(running.settings());
        assert!(!hub.system_echo() && !running.settings().system_echo());

        hub.set_system_echo(true);
        assert!(running.settings().system_echo());
        let (later, _io) = live_audio_media_channel();
        hub.bind(later.settings());
        assert!(later.settings().system_echo());

        hub.set_system_echo(false);
        assert!(!running.settings().system_echo() && !later.settings().system_echo());
    }

    #[test]
    fn a_media_that_stopped_is_no_longer_followed_or_taken_for_a_call() {
        let directory = tempfile::tempdir().unwrap();
        let hub = MediaHub::open(directory.path(), tuned(0));
        assert!(hub.live_media().is_none());

        let (first, _first_io) = live_audio_media_channel();
        let (second, _second_io) = live_audio_media_channel();
        hub.bind(first.settings());
        hub.bind(second.settings());
        assert!(hub.live_media().unwrap().is_same_media(&second.settings()));

        second.stop();
        assert!(
            hub.live_media().unwrap().is_same_media(&first.settings()),
            "the older media still runs"
        );
        first.stop();
        assert!(hub.live_media().is_none());
        hub.set_volume(account(1), muted(), false).unwrap();
        assert_eq!(
            first.settings().peer_volume(account(1)),
            PeerVolume::default()
        );
    }

    #[test]
    fn a_full_hub_takes_no_new_person_but_changes_and_clears_the_known() {
        let directory = tempfile::tempdir().unwrap();
        let hub = MediaHub::open(directory.path(), tuned(0));
        {
            let mut state = hub.state();
            for index in 0..MAX_PEER_VOLUMES {
                let mut bytes = [0_u8; 32];
                bytes[..8].copy_from_slice(&(index as u64).to_le_bytes());
                state.volumes.insert(AccountId::from_bytes(bytes), muted());
            }
        }
        assert_eq!(
            hub.set_volume(account(255), louder(), false),
            Err(VolumeError::Full)
        );
        assert_eq!(
            hub.set_volume(account(255), PeerVolume::default(), false),
            Ok(()),
            "a default volume is nothing to keep"
        );
        let known = *hub.state().volumes.keys().next().unwrap();
        assert_eq!(hub.set_volume(known, louder(), false), Ok(()));
        assert_eq!(hub.set_volume(known, PeerVolume::default(), false), Ok(()));
        assert_eq!(hub.set_volume(account(255), louder(), false), Ok(()));
    }

    #[test]
    fn a_volume_that_could_not_be_saved_still_plays() {
        let directory = tempfile::tempdir().unwrap();
        // The sealed file cannot replace a directory that stands in its place.
        std::fs::create_dir(directory.path().join("voice-peer-volumes.json")).unwrap();
        let hub = MediaHub::open(directory.path(), tuned(0));
        let (handle, _io) = live_audio_media_channel();
        hub.bind(handle.settings());

        assert_eq!(
            hub.set_volume(account(1), muted(), true),
            Err(VolumeError::NotSaved)
        );
        assert_eq!(handle.settings().peer_volume(account(1)), muted());
        assert_eq!(hub.volumes(), vec![(account(1), muted())]);
    }

    #[test]
    fn unreadable_and_invalid_saved_volumes_are_dropped() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(PEER_VOLUMES_FILE);
        std::fs::write(&path, b"{\"volumes\": [").unwrap();
        assert!(
            MediaHub::open(directory.path(), tuned(0))
                .volumes()
                .is_empty()
        );

        let valid = encode_id(account(4).as_bytes());
        hub_store::data_key::write_document(
            directory.path(),
            PEER_VOLUMES_FILE,
            &serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "value": {
                    "volumes": {
                        valid.clone(): { "gainPercent": 20, "muted": false },
                        "not-an-account": { "gainPercent": 20, "muted": false },
                        encode_id(account(5).as_bytes()): { "gainPercent": 900, "muted": false },
                        encode_id(account(6).as_bytes()): { "gainPercent": 100, "muted": false },
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let hub = MediaHub::open(directory.path(), tuned(0));
        assert_eq!(
            hub.volumes(),
            vec![(
                account(4),
                PeerVolume {
                    gain_percent: 20,
                    muted: false,
                }
            )],
            "a bad account, a gain beyond the range and a default volume are dropped"
        );
    }
}
