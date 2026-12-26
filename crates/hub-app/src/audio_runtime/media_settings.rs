//! What a voice session takes from beside its media handle (test round 1,
//! T12, T17 and T27): how the capture chain is tuned, how loud each person
//! and each person's soundboard sounds play on this device, and the input
//! level the session reports. The
//! handle's owner -- the desktop -- sets the first two while the session
//! runs and reads the last; the session reads and reports, so a change needs
//! no restart, and a person's volume set before their link comes up is there
//! when it does.
//!
//! A media pair nobody tunes processes as it always did: Sonora's stages
//! only, the voice gate wide open, every person at their own level. The
//! desktop tunes it from the voice settings before audio flows.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use hub_audio::{CaptureMeter, MeterReading, PeerVolume, SharedTuning, VoiceTuning};
use hub_core::ids::AccountId;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

/// One media pair's settings and level (see the module doc); cloned freely,
/// every clone is the same settings.
#[derive(Clone)]
pub struct VoiceMediaSettings {
    inner: Arc<SettingsInner>,
}

struct SettingsInner {
    tuning: SharedTuning,
    volumes: Mutex<BTreeMap<AccountId, PeerVolume>>,
    /// How loud the soundboard plays (design 4.4), apart from any voice.
    soundboard: Mutex<SoundboardVolumes>,
    /// Wakes the session when a volume changed.
    volumes_changed: Notify,
    meter: CaptureMeter,
    voice_activity: AtomicU64,
    /// The person lets the echo canceller hear the whole system's sound.
    system_echo: AtomicBool,
    stop: CancellationToken,
}

/// The soundboard's master volume and each sender's, by account.
#[derive(Default)]
struct SoundboardVolumes {
    soundboard_master: PeerVolume,
    soundboard_peers: BTreeMap<AccountId, PeerVolume>,
}

impl VoiceMediaSettings {
    /// Settings that end with `stop`, the media's own stop token.
    pub(super) fn new(stop: CancellationToken) -> Self {
        Self {
            inner: Arc::new(SettingsInner {
                tuning: SharedTuning::new(VoiceTuning {
                    ai_noise_suppression: false,
                    gate_sensitivity: 0,
                }),
                volumes: Mutex::new(BTreeMap::new()),
                soundboard: Mutex::new(SoundboardVolumes::default()),
                volumes_changed: Notify::new(),
                meter: CaptureMeter::new(),
                voice_activity: AtomicU64::new(0),
                system_echo: AtomicBool::new(false),
                stop,
            }),
        }
    }

    fn volumes(&self) -> std::sync::MutexGuard<'_, BTreeMap<AccountId, PeerVolume>> {
        self.inner
            .volumes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Retunes the capture chain: the session applies it from its next
    /// frame.
    pub fn set_tuning(&self, tuning: VoiceTuning) {
        self.inner.tuning.set(tuning);
    }

    #[must_use]
    pub fn tuning(&self) -> VoiceTuning {
        self.inner.tuning.get()
    }

    /// Whether the echo canceller may take the whole system's sound as its reference where the
    /// system asks the person for it; whoever opens the devices follows it while they run.
    pub fn set_system_echo(&self, allowed: bool) {
        self.inner.system_echo.store(allowed, Ordering::Release);
    }

    #[must_use]
    pub fn system_echo(&self) -> bool {
        self.inner.system_echo.load(Ordering::Acquire)
    }

    /// Plays `account_id`'s voice at `volume` on this device, on every link
    /// the person has now and on any that comes up later.
    pub fn set_peer_volume(&self, account_id: AccountId, volume: PeerVolume) {
        {
            let mut volumes = self.volumes();
            if volume == PeerVolume::default() {
                volumes.remove(&account_id);
            } else {
                volumes.insert(account_id, volume);
            }
        }
        self.inner.volumes_changed.notify_one();
    }

    /// Replaces every person's volume: those not named play at their own
    /// level.
    pub fn set_peer_volumes(&self, volumes: impl IntoIterator<Item = (AccountId, PeerVolume)>) {
        *self.volumes() = volumes
            .into_iter()
            .filter(|(_, volume)| *volume != PeerVolume::default())
            .collect();
        self.inner.volumes_changed.notify_one();
    }

    fn soundboard(&self) -> std::sync::MutexGuard<'_, SoundboardVolumes> {
        self.inner
            .soundboard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Plays every soundboard sound at `volume` on this device: muted, a
    /// clip keeps its place and plays on when unmuted.
    pub fn set_soundboard_master(&self, volume: PeerVolume) {
        self.soundboard().soundboard_master = volume;
        self.inner.volumes_changed.notify_one();
    }

    #[must_use]
    pub fn soundboard_master(&self) -> PeerVolume {
        self.soundboard().soundboard_master
    }

    /// Replaces every sender's soundboard volume: those not named play at
    /// the master volume. A person's voice volume never touches their
    /// sounds, nor this theirs.
    pub fn set_soundboard_peer_volumes(
        &self,
        volumes: impl IntoIterator<Item = (AccountId, PeerVolume)>,
    ) {
        self.soundboard().soundboard_peers = volumes
            .into_iter()
            .filter(|(_, volume)| *volume != PeerVolume::default())
            .collect();
        self.inner.volumes_changed.notify_one();
    }

    /// How loud `account_id`'s sounds play now, before the master volume.
    #[must_use]
    pub fn soundboard_peer_volume(&self, account_id: AccountId) -> PeerVolume {
        self.soundboard()
            .soundboard_peers
            .get(&account_id)
            .copied()
            .unwrap_or_default()
    }

    /// What the capture level was since the last look; one reader (see
    /// [`CaptureMeter`]).
    pub fn read_meter(&self) -> MeterReading {
        self.inner.meter.read()
    }

    /// Non-consuming actual DSP speech-frame count; UI meter reads never reset it.
    pub fn voice_activity_counter(&self) -> u64 {
        self.inner.voice_activity.load(Ordering::Relaxed)
    }

    pub(super) fn record_voice_activity(&self) {
        let _ =
            self.inner
                .voice_activity
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                    Some(value.saturating_add(1))
                });
    }

    /// Whether the media stopped: nothing runs on it any more.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.inner.stop.is_cancelled()
    }

    /// Whether `other` is this media's settings.
    #[must_use]
    pub fn is_same_media(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// How loud `account_id` plays now.
    pub fn peer_volume(&self, account_id: AccountId) -> PeerVolume {
        self.volumes().get(&account_id).copied().unwrap_or_default()
    }

    /// Resolves once a volume changed since the last time it resolved.
    pub(super) async fn volumes_changed(&self) {
        self.inner.volumes_changed.notified().await;
    }

    /// The session reports the level of the frame it processed.
    pub(super) fn record_capture(&self, reading: MeterReading) {
        self.inner.meter.record(reading.level, reading.open);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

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

    #[test]
    fn speech_observer_is_independent_of_continuous_silent_capture_and_meter_readers() {
        let settings = VoiceMediaSettings::new(CancellationToken::new());
        for _ in 0..1000 {
            settings.record_capture(MeterReading {
                level: 0.0,
                open: true,
            });
        }
        assert_eq!(settings.voice_activity_counter(), 0);
        settings.record_voice_activity();
        assert_eq!(settings.voice_activity_counter(), 1);
        settings.read_meter();
        settings.read_meter();
        assert_eq!(
            settings.voice_activity_counter(),
            1,
            "UI cannot consume native idle's speech observation"
        );
        settings.record_voice_activity();
        assert_eq!(settings.voice_activity_counter(), 2);
    }

    #[test]
    fn a_media_pair_nobody_tunes_processes_as_before() {
        let settings = VoiceMediaSettings::new(CancellationToken::new());
        assert_eq!(
            settings.tuning(),
            VoiceTuning {
                ai_noise_suppression: false,
                gate_sensitivity: 0,
            }
        );
        assert_eq!(settings.peer_volume(account(1)), PeerVolume::default());
        assert_eq!(settings.read_meter(), MeterReading::default());
        assert!(!settings.system_echo(), "the system's sound is asked for");
    }

    #[test]
    fn a_volume_is_kept_per_account_and_a_default_one_is_forgotten() {
        let settings = VoiceMediaSettings::new(CancellationToken::new());
        settings.set_peer_volume(account(1), muted());
        settings.set_peer_volume(
            account(2),
            PeerVolume {
                gain_percent: 150,
                muted: false,
            },
        );
        assert_eq!(settings.peer_volume(account(1)), muted());
        assert_eq!(settings.peer_volume(account(2)).gain_percent, 150);
        assert_eq!(settings.peer_volume(account(3)), PeerVolume::default());

        settings.set_peer_volume(account(1), PeerVolume::default());
        assert_eq!(settings.peer_volume(account(1)), PeerVolume::default());
        assert_eq!(settings.volumes().len(), 1, "only what differs is kept");

        settings.set_peer_volumes([(account(3), muted()), (account(4), PeerVolume::default())]);
        assert_eq!(settings.peer_volume(account(2)), PeerVolume::default());
        assert_eq!(settings.peer_volume(account(3)), muted());
        assert_eq!(settings.volumes().len(), 1);
    }

    #[test]
    fn a_clone_is_the_same_settings_and_the_tuning_reaches_it() {
        let settings = VoiceMediaSettings::new(CancellationToken::new());
        let other = VoiceMediaSettings::new(CancellationToken::new());
        let clone = settings.clone();
        assert!(settings.is_same_media(&clone));
        assert!(!settings.is_same_media(&other));

        clone.set_tuning(VoiceTuning {
            ai_noise_suppression: true,
            gate_sensitivity: 40,
        });
        assert_eq!(settings.tuning().gate_sensitivity, 40);
        assert!(settings.tuning().ai_noise_suppression);

        clone.set_peer_volume(account(9), muted());
        assert_eq!(settings.peer_volume(account(9)), muted());
    }

    #[test]
    fn the_settings_end_with_their_media() {
        let stop = CancellationToken::new();
        let settings = VoiceMediaSettings::new(stop.clone());
        assert!(!settings.is_stopped());
        stop.cancel();
        assert!(settings.is_stopped());
    }

    #[test]
    fn the_session_reports_the_capture_level_and_the_owner_reads_it_once() {
        let settings = VoiceMediaSettings::new(CancellationToken::new());
        settings.record_capture(MeterReading {
            level: 0.5,
            open: true,
        });
        let reading = settings.read_meter();
        assert!((reading.level - 0.5).abs() < 0.001);
        assert!(reading.open);
        assert_eq!(settings.read_meter(), MeterReading::default());
    }

    #[tokio::test]
    async fn a_volume_change_wakes_the_session_even_when_it_was_busy_meanwhile() {
        let settings = VoiceMediaSettings::new(CancellationToken::new());
        // Nothing changed: the session keeps waiting.
        assert!(
            tokio::time::timeout(Duration::from_millis(30), settings.volumes_changed())
                .await
                .is_err()
        );

        // The change lands while the session is not waiting: its permit stays.
        settings.set_peer_volume(account(1), muted());
        tokio::time::timeout(Duration::from_secs(1), settings.volumes_changed())
            .await
            .expect("the change was kept for the session");
        assert!(
            tokio::time::timeout(Duration::from_millis(30), settings.volumes_changed())
                .await
                .is_err(),
            "and counted once"
        );
    }
}
