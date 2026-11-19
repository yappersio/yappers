//! Sums the decoded 20 ms frames of every remote sender into one playback
//! frame, which is also the echo canceller's far-end reference. Each sender
//! plays at the volume this device gave the person behind it (test round 1,
//! T12): a gain and a local mute, applied before the limiter. The sound of a
//! screen share this device watches (T13) is one more source, at a volume of
//! its own that no person's volume touches.

use std::collections::BTreeMap;

use crate::{FRAME_SAMPLES_PER_CHANNEL, VoiceMediaError};

/// Largest absolute sample the mixer's limiter lets through, about -0.9 dBFS,
/// so a loud crowd is turned down instead of clipping.
pub const MAX_MIX_SAMPLE: i16 = 29_491;
/// How far the limiter's gain may recover toward unity per 20 ms frame: from
/// its deepest cut back to unity in about 400 ms.
const GAIN_RELEASE_PER_FRAME: f32 = 0.05;
/// The loudest a person can be turned up to, in percent of their own level.
pub const MAX_PEER_GAIN_PERCENT: u16 = 200;
/// A person's level as sent, in percent.
const UNITY_GAIN_PERCENT: u16 = 100;

/// How loud one person plays on this device: a gain and a local mute.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PeerVolume {
    /// `0..=`[`MAX_PEER_GAIN_PERCENT`], `100` as the person sends.
    pub gain_percent: u16,
    /// Nothing of the person plays, whatever the gain says.
    pub muted: bool,
}

impl Default for PeerVolume {
    fn default() -> Self {
        Self {
            gain_percent: UNITY_GAIN_PERCENT,
            muted: false,
        }
    }
}

impl PeerVolume {
    /// What every person's samples are multiplied by: `0.0` while muted, else
    /// the gain, held to [`MAX_PEER_GAIN_PERCENT`].
    #[must_use]
    pub fn factor(self) -> f32 {
        if self.muted {
            0.0
        } else {
            f32::from(self.gain_percent.min(MAX_PEER_GAIN_PERCENT)) / 100.0
        }
    }
}

/// One sender's factor as the mixer applies it: where its last frame ended
/// and where the next one goes, so a change ramps across one frame.
#[derive(Clone, Copy)]
struct PeerGain {
    current: f32,
    target: f32,
}

/// Mixes the receivers' frames with a peak limiter. The gain drops within
/// the frame, before the first sample that would exceed [`MAX_MIX_SAMPLE`],
/// and recovers gradually, so the mix never clips and does not pump from
/// frame to frame.
///
/// A sender with a volume (see [`Self::set_volume`]) is scaled as it is added
/// to the sum, ahead of the limiter, so a person turned up cannot clip the
/// mix either; so is a watched stream's sound (see
/// [`Self::set_stream_volume`]). `K` names a sender: the caller's key for a
/// remote speaker, whichever link its frames arrive on.
pub struct VoiceMixer<K, S = K> {
    gain: f32,
    sum: Vec<i32>,
    peers: BTreeMap<K, PeerGain>,
    stream: PeerGain,
    sounds: BTreeMap<S, PeerGain>,
    sound_master: PeerGain,
}

impl<K: Ord + Copy> VoiceMixer<K, K> {
    /// A mixer whose sound senders share the voice sender type.
    #[must_use]
    pub fn new() -> Self {
        Self::new_with_sounds()
    }
}

impl<K: Ord + Copy, S: Ord + Copy> VoiceMixer<K, S> {
    /// A mixer with a separate key type for soundboard senders.
    #[must_use]
    pub fn new_with_sounds() -> Self {
        Self {
            gain: 1.0,
            sum: vec![0; FRAME_SAMPLES_PER_CHANNEL],
            peers: BTreeMap::new(),
            stream: PeerGain {
                current: 1.0,
                target: 1.0,
            },
            sounds: BTreeMap::new(),
            sound_master: PeerGain {
                current: 1.0,
                target: 1.0,
            },
        }
    }

    /// Plays `sender` at `volume` from its next frame on. The change ramps
    /// across that frame; a sender with no earlier volume plays at it from
    /// its first sample.
    pub fn set_volume(&mut self, sender: K, volume: PeerVolume) {
        let target = volume.factor();
        self.peers
            .entry(sender)
            .and_modify(|peer| peer.target = target)
            .or_insert(PeerGain {
                current: target,
                target,
            });
    }

    /// Forgets `sender`'s volume, as it leaves the session.
    pub fn forget(&mut self, sender: K) {
        self.peers.remove(&sender);
    }

    /// Plays the watched stream's sound at `volume` from its next frame on;
    /// the change ramps across that frame.
    pub fn set_stream_volume(&mut self, volume: PeerVolume) {
        self.stream.target = volume.factor();
    }

    /// Plays one sender's soundboard clips at `volume` from the next frame
    /// on. This gain is separate from the sender's voice volume.
    pub fn set_sound_volume(&mut self, sender: S, volume: PeerVolume) {
        let target = volume.factor();
        self.sounds
            .entry(sender)
            .and_modify(|sound| sound.target = target)
            .or_insert(PeerGain {
                current: target,
                target,
            });
    }

    /// Forgets one sender's sound volume, as it leaves the call.
    pub fn forget_sound(&mut self, sender: S) {
        self.sounds.remove(&sender);
    }

    /// Plays every soundboard clip at `volume` from the next frame on, on top
    /// of each sender's own sound volume.
    pub fn set_sound_master_volume(&mut self, volume: PeerVolume) {
        self.sound_master.target = volume.factor();
    }

    /// Mixes one 20 ms frame per contributing sender, and the watched
    /// stream's sound when it has a frame, into one playback frame, or
    /// returns `None` when nothing contributed.
    pub fn mix<'a>(
        &mut self,
        frames: impl IntoIterator<Item = (K, &'a [i16])>,
        stream: Option<&'a [i16]>,
    ) -> Result<Option<Vec<i16>>, VoiceMediaError> {
        self.mix_with_sounds(frames, stream, std::iter::empty())
    }

    /// [`Self::mix`] with soundboard clips as a third source list. Each sound
    /// is scaled by the master sound gain and its sender's own sound gain;
    /// either mute makes it silent. The same peak limiter covers the sum.
    pub fn mix_with_sounds<'a>(
        &mut self,
        frames: impl IntoIterator<Item = (K, &'a [i16])>,
        stream: Option<&'a [i16]>,
        sounds: impl IntoIterator<Item = (S, &'a [i16])>,
    ) -> Result<Option<Vec<i16>>, VoiceMediaError> {
        self.sum.fill(0);
        let mut contributors = 0_usize;
        for (sender, frame) in frames {
            if frame.len() != FRAME_SAMPLES_PER_CHANNEL {
                return Err(VoiceMediaError::MixFrameSize(frame.len()));
            }
            match self.peers.get_mut(&sender) {
                Some(peer) => add_scaled(&mut self.sum, frame, peer),
                None => add_plain(&mut self.sum, frame),
            }
            contributors += 1;
        }
        if let Some(frame) = stream {
            if frame.len() != FRAME_SAMPLES_PER_CHANNEL {
                return Err(VoiceMediaError::MixFrameSize(frame.len()));
            }
            add_scaled(&mut self.sum, frame, &mut self.stream);
            contributors += 1;
        }
        let master_start = self.sound_master.current;
        let master_target = self.sound_master.target;
        for (sender, frame) in sounds {
            if frame.len() != FRAME_SAMPLES_PER_CHANNEL {
                return Err(VoiceMediaError::MixFrameSize(frame.len()));
            }
            let sound = self.sounds.entry(sender).or_insert(PeerGain {
                current: 1.0,
                target: 1.0,
            });
            add_ramped(
                &mut self.sum,
                frame,
                master_start * sound.current,
                master_target * sound.target,
            );
            sound.current = sound.target;
            contributors += 1;
        }
        self.sound_master.current = master_target;
        if contributors == 0 {
            return Ok(None);
        }

        let limit = f32::from(MAX_MIX_SAMPLE);
        let peak = self
            .sum
            .iter()
            .map(|total| total.unsigned_abs())
            .max()
            .unwrap_or(0);
        let target = if peak > u32::from(MAX_MIX_SAMPLE.unsigned_abs()) {
            limit / peak as f32
        } else {
            1.0
        };
        let start = self.gain;
        let end = if target <= start {
            target
        } else {
            (start + GAIN_RELEASE_PER_FRAME).min(target)
        };
        // A falling gain ramps down before the first sample that needs it,
        // so the frame starts where the last one ended and every sample stays
        // within the limit; a rising one ramps across the frame and never
        // passes this frame's target.
        let ramp_samples = if end < start {
            self.sum
                .iter()
                .position(|total| total.unsigned_abs() as f32 * start > limit)
                .unwrap_or(FRAME_SAMPLES_PER_CHANNEL)
        } else {
            FRAME_SAMPLES_PER_CHANNEL
        };
        let step = (end - start) / ramp_samples.max(1) as f32;
        let pcm = self
            .sum
            .iter()
            .enumerate()
            .map(|(index, total)| {
                let gain = if index < ramp_samples {
                    start + step * (index + 1) as f32
                } else {
                    end
                };
                (*total as f32 * gain).round().clamp(-limit, limit) as i16
            })
            .collect();
        self.gain = end;
        Ok(Some(pcm))
    }
}

impl<K: Ord + Copy, S: Ord + Copy> Default for VoiceMixer<K, S> {
    fn default() -> Self {
        Self::new_with_sounds()
    }
}

/// Adds `frame` to `sum` at `gain`, ramping to its target across the frame.
fn add_scaled(sum: &mut [i32], frame: &[i16], gain: &mut PeerGain) {
    if gain.current != 1.0 || gain.target != 1.0 {
        add_ramped(sum, frame, gain.current, gain.target);
        gain.current = gain.target;
    } else {
        add_plain(sum, frame);
    }
}

/// Adds `frame` to `sum` as it is.
fn add_plain(sum: &mut [i32], frame: &[i16]) {
    for (total, sample) in sum.iter_mut().zip(frame) {
        *total = total.saturating_add(i32::from(*sample));
    }
}

/// Adds `frame` to `sum` while its factor moves in a straight line from
/// `start` to `end` across the frame.
fn add_ramped(sum: &mut [i32], frame: &[i16], start: f32, end: f32) {
    let step = (end - start) / frame.len() as f32;
    for (index, (total, sample)) in sum.iter_mut().zip(frame).enumerate() {
        let factor = start + step * (index + 1) as f32;
        *total = total.saturating_add((f32::from(*sample) * factor).round() as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: [i16; FRAME_SAMPLES_PER_CHANNEL] = [1_000; FRAME_SAMPLES_PER_CHANNEL];

    fn mixed(mixer: &mut VoiceMixer<u8, u16>, sounds: &[(u16, &[i16])]) -> Vec<i16> {
        mixer
            .mix_with_sounds(std::iter::empty(), None, sounds.iter().copied())
            .unwrap()
            .unwrap()
    }

    #[test]
    fn a_sound_is_scaled_by_master_and_sender_gain() {
        let mut mixer = VoiceMixer::<u8, u16>::new_with_sounds();
        assert_eq!(*mixed(&mut mixer, &[(1, &FRAME)]).last().unwrap(), 1_000);

        mixer.set_sound_volume(
            1,
            PeerVolume {
                gain_percent: 50,
                muted: false,
            },
        );
        assert_eq!(*mixed(&mut mixer, &[(1, &FRAME)]).last().unwrap(), 500);

        mixer.set_sound_master_volume(PeerVolume {
            gain_percent: 200,
            muted: false,
        });
        assert_eq!(*mixed(&mut mixer, &[(1, &FRAME)]).last().unwrap(), 1_000);

        mixer.set_sound_volume(
            1,
            PeerVolume {
                gain_percent: 100,
                muted: true,
            },
        );
        assert_eq!(*mixed(&mut mixer, &[(1, &FRAME)]).last().unwrap(), 0);
        mixer.set_sound_master_volume(PeerVolume {
            gain_percent: 100,
            muted: true,
        });
        assert_eq!(*mixed(&mut mixer, &[(1, &FRAME)]).last().unwrap(), 0);
    }

    #[test]
    fn two_senders_mix_and_the_limiter_still_clamps() {
        let mut mixer = VoiceMixer::<u8, u16>::new_with_sounds();
        let loud = [20_000_i16; FRAME_SAMPLES_PER_CHANNEL];
        let out = mixed(&mut mixer, &[(1, &loud), (2, &loud)]);
        assert_eq!(out[0], MAX_MIX_SAMPLE);
        assert!(out.iter().all(|sample| *sample <= MAX_MIX_SAMPLE));
    }

    #[test]
    fn an_empty_sound_list_leaves_voice_and_stream_unchanged() {
        let voice = [500_i16; FRAME_SAMPLES_PER_CHANNEL];
        let stream = [300_i16; FRAME_SAMPLES_PER_CHANNEL];
        let expected = vec![800_i16; FRAME_SAMPLES_PER_CHANNEL];

        let mut with = VoiceMixer::<u8, u16>::new_with_sounds();
        assert_eq!(
            with.mix_with_sounds(
                std::iter::once((1_u8, voice.as_slice())),
                Some(&stream),
                std::iter::empty::<(u16, &[i16])>(),
            )
            .unwrap(),
            Some(expected.clone())
        );
        let mut without = VoiceMixer::<u8, u16>::new_with_sounds();
        assert_eq!(
            without
                .mix(std::iter::once((1_u8, voice.as_slice())), Some(&stream))
                .unwrap(),
            Some(expected)
        );
    }
}
