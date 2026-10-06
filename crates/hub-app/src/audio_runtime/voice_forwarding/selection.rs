//! The loudest speakers a forwarder sends its listeners (P-VOICE-FORWARDERS
//! section 3.5).
//!
//! Every frame states its speaker's level, as RFC 6464 counts it, and
//! whether it is voiced. A speaker's score is the mean loudness of its voiced
//! frames over the last [`SCORE_WINDOW_MS`]. The selection holds
//! [`VOICE_FORWARD_SPEAKERS`] + 1 speakers, so each listener still gets the
//! loudest three once its own voice is left out:
//!
//! - a free slot goes to the loudest unselected speaker with a voiced frame
//!   in the window;
//! - a selected speaker keeps its slot until [`HANGOVER_MS`] pass without a
//!   voiced frame, at the score it last had, so nobody is cut mid-word;
//! - a challenger takes the slot of the quietest selected speaker only when
//!   its score beats that one by [`CHALLENGE_DB`] for [`CHALLENGE_MS`].
//!
//! The caller observes only speakers that may be heard: a speaker without
//! Speak standing never reaches the selection, and one that loses it is
//! forgotten at once.

use std::collections::{BTreeMap, VecDeque};

use hub_core::voice_bundle::VOICE_LEVEL_SILENT;

use super::VOICE_FORWARD_SPEAKERS;
use crate::audio_runtime::voice_engine::VoiceSpeaker;

/// How far back a speaker's score reaches.
pub(crate) const SCORE_WINDOW_MS: u64 = 200;
/// How long a selected speaker keeps its slot without a voiced frame.
pub(crate) const HANGOVER_MS: u64 = 600;
/// How much louder a challenger must be than the quietest selected speaker.
pub(crate) const CHALLENGE_DB: u16 = 6;
/// How long a challenger must stay that much louder.
pub(crate) const CHALLENGE_MS: u64 = 100;
/// How many speakers the selection holds.
pub(crate) const SELECTED_SPEAKERS: usize = VOICE_FORWARD_SPEAKERS + 1;

#[derive(Default)]
struct Talker {
    /// Its voiced frames in the window: when, and how loud (127 less the
    /// stated level, so louder is more).
    frames: VecDeque<(u64, u16)>,
    last_voiced_ms: Option<u64>,
    /// Its score when it last had a voiced frame.
    last_score: u16,
    /// Since when it has beaten the quietest selected speaker.
    challenge_since_ms: Option<u64>,
}

impl Talker {
    fn prune(&mut self, now_ms: u64) {
        while self
            .frames
            .front()
            .is_some_and(|(at_ms, _)| now_ms.saturating_sub(*at_ms) > SCORE_WINDOW_MS)
        {
            self.frames.pop_front();
        }
    }

    /// The mean loudness of the frames in the window, else the last score
    /// while in the hangover, else 0.
    fn score(&self, now_ms: u64) -> u16 {
        if !self.frames.is_empty() {
            let sum: u32 = self.frames.iter().map(|(_, loud)| u32::from(*loud)).sum();
            return u16::try_from(sum / self.frames.len() as u32).unwrap_or(u16::MAX);
        }
        if self.in_hangover(now_ms) {
            self.last_score
        } else {
            0
        }
    }

    fn in_hangover(&self, now_ms: u64) -> bool {
        self.last_voiced_ms
            .is_some_and(|voiced_ms| now_ms.saturating_sub(voiced_ms) <= HANGOVER_MS)
    }
}

/// One forwarder's selection (see the module doc).
#[derive(Default)]
pub(crate) struct SpeakerSelection {
    talkers: BTreeMap<VoiceSpeaker, Talker>,
    selected: Vec<VoiceSpeaker>,
}

impl SpeakerSelection {
    /// One frame of `speaker`'s at `now_ms`: its stated `level` and whether
    /// it is voiced.
    pub(crate) fn observe(&mut self, speaker: VoiceSpeaker, level: u8, voiced: bool, now_ms: u64) {
        let talker = self.talkers.entry(speaker).or_default();
        if !voiced {
            return;
        }
        let loudness = u16::from(VOICE_LEVEL_SILENT - level.min(VOICE_LEVEL_SILENT));
        talker.frames.push_back((now_ms, loudness));
        talker.prune(now_ms);
        talker.last_voiced_ms = Some(now_ms);
        talker.last_score = talker.score(now_ms);
    }

    /// `speaker` left the call or may no longer be heard: it leaves its slot
    /// at once.
    pub(crate) fn forget(&mut self, speaker: VoiceSpeaker) {
        self.talkers.remove(&speaker);
        self.selected.retain(|selected| *selected != speaker);
    }

    /// The selection at `now_ms`, loudest first.
    pub(crate) fn update(&mut self, now_ms: u64) -> Vec<VoiceSpeaker> {
        for talker in self.talkers.values_mut() {
            talker.prune(now_ms);
        }
        let talkers = &self.talkers;
        self.selected.retain(|speaker| {
            talkers
                .get(speaker)
                .is_some_and(|talker| talker.in_hangover(now_ms))
        });
        let mut candidates: Vec<(u16, VoiceSpeaker)> = self
            .talkers
            .iter()
            .filter(|(speaker, talker)| {
                !talker.frames.is_empty() && !self.selected.contains(speaker)
            })
            .map(|(speaker, talker)| (talker.score(now_ms), *speaker))
            .collect();
        candidates.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));

        let mut challenged = Vec::new();
        for (score, candidate) in candidates {
            if self.selected.len() < SELECTED_SPEAKERS {
                self.selected.push(candidate);
                continue;
            }
            let Some((quietest_at, quietest_score)) = self
                .selected
                .iter()
                .enumerate()
                .map(|(index, speaker)| (index, self.score_of(*speaker, now_ms)))
                .min_by_key(|(_, score)| *score)
            else {
                continue;
            };
            if score < quietest_score.saturating_add(CHALLENGE_DB) {
                continue;
            }
            challenged.push(candidate);
            let Some(talker) = self.talkers.get_mut(&candidate) else {
                continue;
            };
            let since = *talker.challenge_since_ms.get_or_insert(now_ms);
            if now_ms.saturating_sub(since) >= CHALLENGE_MS {
                talker.challenge_since_ms = None;
                self.selected[quietest_at] = candidate;
            }
        }
        for (speaker, talker) in &mut self.talkers {
            if !challenged.contains(speaker) {
                talker.challenge_since_ms = None;
            }
        }
        let mut selected = self.selected.clone();
        selected.sort_by(|left, right| {
            self.score_of(*right, now_ms)
                .cmp(&self.score_of(*left, now_ms))
                .then(left.cmp(right))
        });
        selected
    }

    /// What a forwarder sends `listener`: the selection without the
    /// listener itself, loudest first, at most `limit` (the listener's step,
    /// 0 while it is deafened).
    pub(crate) fn for_listener(
        &self,
        listener: VoiceSpeaker,
        limit: usize,
        now_ms: u64,
    ) -> Vec<VoiceSpeaker> {
        let mut speakers: Vec<VoiceSpeaker> = self
            .selected
            .iter()
            .copied()
            .filter(|speaker| *speaker != listener)
            .collect();
        speakers.sort_by(|left, right| {
            self.score_of(*right, now_ms)
                .cmp(&self.score_of(*left, now_ms))
                .then(left.cmp(right))
        });
        speakers.truncate(limit);
        speakers
    }

    fn score_of(&self, speaker: VoiceSpeaker, now_ms: u64) -> u16 {
        self.talkers
            .get(&speaker)
            .map_or(0, |talker| talker.score(now_ms))
    }
}

#[cfg(test)]
mod tests {
    use hub_core::ids::{AccountId, DeviceId};

    use super::*;

    fn speaker(index: u8) -> VoiceSpeaker {
        VoiceSpeaker {
            account_id: AccountId::from_bytes([index; 32]),
            device_id: DeviceId::from_bytes([index; 32]),
        }
    }

    /// Every speaker of `levels` speaks one voiced frame each 20 ms from
    /// `from_ms` until before `to_ms`, the selection updated after each.
    fn speak(
        selection: &mut SpeakerSelection,
        levels: &[(u8, u8)],
        from_ms: u64,
        to_ms: u64,
    ) -> Vec<VoiceSpeaker> {
        let mut selected = Vec::new();
        for now_ms in (from_ms..to_ms).step_by(20) {
            for (index, level) in levels {
                selection.observe(speaker(*index), *level, true, now_ms);
            }
            selected = selection.update(now_ms);
        }
        selected
    }

    #[test]
    fn the_loudest_three_are_selected_and_a_listener_never_gets_itself() {
        let mut selection = SpeakerSelection::default();
        // Five speakers, -10 dBov the loudest to -50 dBov the quietest.
        let levels = [(1, 30), (2, 10), (3, 50), (4, 20), (5, 40)];
        let selected = speak(&mut selection, &levels, 0, 200);
        assert_eq!(selected, [speaker(2), speaker(4), speaker(1), speaker(5)]);
        // A listener among them gets the other three loudest.
        assert_eq!(
            selection.for_listener(speaker(4), VOICE_FORWARD_SPEAKERS, 200),
            [speaker(2), speaker(1), speaker(5)]
        );
        // One that is not gets the loudest three, fewer at a lower step.
        assert_eq!(
            selection.for_listener(speaker(9), VOICE_FORWARD_SPEAKERS, 200),
            [speaker(2), speaker(4), speaker(1)]
        );
        assert_eq!(selection.for_listener(speaker(9), 1, 200), [speaker(2)]);
    }

    #[test]
    fn a_selected_speaker_keeps_its_slot_through_the_hangover() {
        let mut selection = SpeakerSelection::default();
        speak(
            &mut selection,
            &[(1, 20), (2, 20), (3, 20), (4, 20)],
            0,
            200,
        );
        // Speaker 1 pauses; a fifth, just as loud, waits for a slot.
        let rest = [(2, 20), (3, 20), (4, 20), (5, 20)];
        let selected = speak(&mut selection, &rest, 200, 700);
        assert!(
            selected.contains(&speaker(1)),
            "a pause inside the hangover"
        );
        assert!(!selected.contains(&speaker(5)));
        // Past 600 ms of silence the slot is free.
        let selected = speak(&mut selection, &rest, 700, 840);
        assert!(!selected.contains(&speaker(1)));
        assert!(selected.contains(&speaker(5)));
    }

    #[test]
    fn a_challenger_needs_six_db_for_a_hundred_ms() {
        let mut selection = SpeakerSelection::default();
        let held = [(1, 30), (2, 30), (3, 30), (4, 30)];
        speak(&mut selection, &held, 0, 200);
        // 5 dB louder is not enough, however long.
        let mut louder = held.to_vec();
        louder.push((5, 25));
        let selected = speak(&mut selection, &louder, 200, 1_000);
        assert!(!selected.contains(&speaker(5)));
        // 6 dB louder wins after 100 ms, not before.
        let mut loudest = held.to_vec();
        loudest.push((6, 24));
        let selected = speak(&mut selection, &loudest, 1_000, 1_080);
        assert!(!selected.contains(&speaker(6)));
        let selected = speak(&mut selection, &loudest, 1_080, 1_140);
        assert!(selected.contains(&speaker(6)));
        assert_eq!(selected.len(), SELECTED_SPEAKERS);
    }

    #[test]
    fn a_forgotten_speaker_leaves_its_slot_at_once() {
        let mut selection = SpeakerSelection::default();
        speak(&mut selection, &[(1, 10), (2, 20)], 0, 100);
        selection.forget(speaker(1));
        assert_eq!(selection.update(100), [speaker(2)]);
        // Unvoiced frames, comfort noise, never win a slot.
        selection.observe(speaker(3), 0, false, 120);
        assert_eq!(selection.update(120), [speaker(2)]);
    }

    #[test]
    fn a_deafened_listener_gets_nothing() {
        let mut selection = SpeakerSelection::default();
        speak(&mut selection, &[(1, 10), (2, 20)], 0, 100);
        assert!(selection.for_listener(speaker(9), 0, 100).is_empty());
    }
}
