//! Who speaks in one voice session (plan slice V8): the time of the last
//! voiced frame this device encoded, and of the last voiced frame each remote
//! speaker delivered as the engine takes it, over whatever link.
//! Discontinuous transmission leaves silence unsent, so a frame is voiced
//! when it is sent and continues the sender's frame before it: the first
//! packet after a pause does not
//! count, since discontinuous transmission sends one such packet alone now
//! and then to refresh comfort noise, and speech starts counting one frame
//! later. A sender counts as speaking for [`VOICE_SPEAKING_HOLD`] after its
//! last voiced frame.
//!
//! Recording a voiced frame costs a lock and a map write; whoever follows the
//! activity is woken only when a sender starts speaking or this device stops
//! by muting, and reads when each speaker stops counting from
//! [`VoiceActivity::speaking`], so it never polls.

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use super::voice_engine::VoiceSpeaker;
use tokio::{sync::Notify, time::Instant};

/// How long a sender counts as speaking after its last voiced frame.
pub(crate) const VOICE_SPEAKING_HOLD: Duration = Duration::from_millis(300);

/// The voiced frames of one voice session (see the module doc).
#[derive(Default)]
pub(crate) struct VoiceActivity {
    state: Mutex<ActivityState>,
    /// Stores one wake for whoever follows the activity.
    changed: Notify,
}

#[derive(Default)]
struct ActivityState {
    local: Option<Instant>,
    remote: BTreeMap<VoiceSpeaker, Instant>,
}

/// Who speaks at one instant: this device and each remote speaker that does, with when each stops counting unless it speaks again.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct VoiceSpeaking {
    pub(crate) local: Option<Instant>,
    pub(crate) remote: Vec<(VoiceSpeaker, Instant)>,
}

/// Whether a sender whose last voiced frame was at `last` speaks at `now`.
fn speaks(last: Instant, now: Instant) -> bool {
    now < last + VOICE_SPEAKING_HOLD
}

impl VoiceActivity {
    fn state(&self) -> MutexGuard<'_, ActivityState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// This device encoded a voiced frame at `at`.
    pub(crate) fn voiced_local(&self, at: Instant) {
        let started = {
            let mut state = self.state();
            let started = state.local.is_none_or(|last| !speaks(last, at));
            state.local = Some(at);
            started
        };
        if started {
            self.changed.notify_one();
        }
    }

    /// `speaker` delivered a voiced frame at `at`.
    pub(crate) fn voiced(&self, speaker: VoiceSpeaker, at: Instant) {
        let started = self
            .state()
            .remote
            .insert(speaker, at)
            .is_none_or(|last| !speaks(last, at));
        if started {
            self.changed.notify_one();
        }
    }

    /// This device muted: it stops speaking at once.
    pub(crate) fn clear_local(&self) {
        let cleared = self.state().local.take().is_some();
        if cleared {
            self.changed.notify_one();
        }
    }

    /// `speaker` left the session.
    pub(crate) fn forget(&self, speaker: VoiceSpeaker) {
        self.state().remote.remove(&speaker);
    }

    /// Who speaks at `now`, remote speakers in key order.
    pub(crate) fn speaking(&self, now: Instant) -> VoiceSpeaking {
        let state = self.state();
        VoiceSpeaking {
            local: state
                .local
                .filter(|last| speaks(*last, now))
                .map(|last| last + VOICE_SPEAKING_HOLD),
            remote: state
                .remote
                .iter()
                .filter(|(_, last)| speaks(**last, now))
                .map(|(speaker, last)| (*speaker, *last + VOICE_SPEAKING_HOLD))
                .collect(),
        }
    }

    /// Resolves once a sender started speaking or this device muted since
    /// the last time it resolved.
    pub(crate) async fn changed(&self) {
        self.changed.notified().await;
    }
}

#[cfg(test)]
mod tests {
    use hub_core::ids::{AccountId, DeviceId};

    use super::*;

    #[test]
    fn a_sender_speaks_for_the_hold_after_its_last_voiced_frame() {
        let activity = VoiceActivity::default();
        let start = Instant::now();
        let speaker = VoiceSpeaker {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([1; 32]),
        };
        activity.voiced(speaker, start);
        activity.voiced(speaker, start + Duration::from_millis(100));
        let until = start + Duration::from_millis(100) + VOICE_SPEAKING_HOLD;
        assert_eq!(
            activity.speaking(until - Duration::from_millis(1)).remote,
            vec![(speaker, until)]
        );
        assert!(activity.speaking(until).remote.is_empty());
    }

    #[test]
    fn muting_ends_this_devices_speaking_at_once() {
        let activity = VoiceActivity::default();
        let start = Instant::now();
        activity.voiced_local(start);
        assert_eq!(
            activity.speaking(start).local,
            Some(start + VOICE_SPEAKING_HOLD)
        );
        activity.clear_local();
        assert_eq!(activity.speaking(start), VoiceSpeaking::default());
    }
}
