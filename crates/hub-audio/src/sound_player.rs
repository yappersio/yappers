//! The soundboard's local play queue (2026-11-18 design, section 4.4): one
//! decoded clip per sender, advanced one 20 ms frame per playout tick.
//!
//! The mixer owns gain and mute; this player owns only which clip is active
//! and where it is. A new play from the same sender replaces the previous
//! clip, and a different sender may overlap.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::{FRAME_SAMPLES_PER_CHANNEL, SoundClip};

/// One active play: its clip and the next frame to return.
#[derive(Clone)]
struct ActivePlay {
    clip: Arc<SoundClip>,
    position: usize,
}

/// The clips playing on this device, keyed by whoever started them.
pub struct SoundPlayer<S: Ord + Copy> {
    active: BTreeMap<S, ActivePlay>,
}

impl<S: Ord + Copy> Default for SoundPlayer<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: Ord + Copy> SoundPlayer<S> {
    #[must_use]
    pub fn new() -> Self {
        Self {
            active: BTreeMap::new(),
        }
    }

    /// Starts `clip` for `sender`, replacing whatever that sender had
    /// playing. Returns whether it replaced an earlier play.
    pub fn start(&mut self, sender: S, clip: Arc<SoundClip>) -> bool {
        self.active
            .insert(sender, ActivePlay { clip, position: 0 })
            .is_some()
    }

    /// Stops `sender`'s clip, if one is playing.
    pub fn stop(&mut self, sender: S) {
        self.active.remove(&sender);
    }

    /// Stops every clip.
    pub fn clear(&mut self) {
        self.active.clear();
    }

    /// Whether any clip is playing.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        !self.active.is_empty()
    }

    /// The senders with a clip playing now.
    pub fn playing(&self) -> impl Iterator<Item = S> + '_ {
        self.active.keys().copied()
    }

    /// One frame of every clip still playing, and advances each by 20 ms.
    /// Clips that ended are forgotten. An empty result means silence.
    pub fn next_frame(&mut self) -> Vec<(S, [i16; FRAME_SAMPLES_PER_CHANNEL])> {
        let mut frames = Vec::with_capacity(self.active.len());
        let mut finished = Vec::new();
        for (sender, play) in &mut self.active {
            match play.clip.frame_at(play.position) {
                Some(frame) => {
                    frames.push((*sender, *frame));
                    play.position += 1;
                }
                None => finished.push(*sender),
            }
        }
        for sender in finished {
            self.active.remove(&sender);
        }
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SoundClip;

    fn clip(frames: usize, sample: i16) -> Arc<SoundClip> {
        SoundClip::from_frames(vec![[sample; FRAME_SAMPLES_PER_CHANNEL]; frames], 100)
            .unwrap()
            .into()
    }

    #[test]
    fn a_new_play_from_the_same_sender_replaces_the_old_one() {
        let mut player = SoundPlayer::<u8>::new();
        assert!(!player.start(1, clip(5, 10)));
        assert!(player.start(1, clip(5, 20)));
        assert_eq!(
            player.next_frame(),
            vec![(1, [20; FRAME_SAMPLES_PER_CHANNEL])]
        );
    }

    #[test]
    fn different_senders_overlap_and_finished_clips_are_forgotten() {
        let mut player = SoundPlayer::<u8>::new();
        player.start(1, clip(5, 10));
        player.start(2, clip(2, 20));
        assert_eq!(player.next_frame().len(), 2);
        assert_eq!(player.next_frame().len(), 2);
        assert_eq!(
            player.next_frame(),
            vec![(1, [10; FRAME_SAMPLES_PER_CHANNEL])]
        );
        assert_eq!(
            player.next_frame(),
            vec![(1, [10; FRAME_SAMPLES_PER_CHANNEL])]
        );
        assert_eq!(
            player.next_frame(),
            vec![(1, [10; FRAME_SAMPLES_PER_CHANNEL])]
        );
        assert!(player.next_frame().is_empty());
        assert!(!player.is_playing());
    }

    #[test]
    fn stop_and_clear_end_plays_without_touching_the_others() {
        let mut player = SoundPlayer::<u8>::new();
        player.start(1, clip(5, 10));
        player.start(2, clip(5, 20));
        player.stop(1);
        assert_eq!(player.playing().collect::<Vec<_>>(), vec![2]);
        player.clear();
        assert!(player.next_frame().is_empty());
    }
}
