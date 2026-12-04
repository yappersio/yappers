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
/// The most remote voices one tick mixes, as WebRTC's audio mixer
/// (`kMaximumAmountOfMixedAudioSources`): speaking voices first, loudest first, and comfort
/// noise only in a slot no speaker needs (see [`VoiceMixer::mix_voices_with_sounds`]).
pub const MAX_MIXED_VOICES: usize = 3;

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
    /// The voices [`Self::mix_voices_with_sounds`] mixed last tick, and those it left out.
    mixed: Vec<K>,
    left_out: Vec<K>,
}

/// How one frame's factor moves across the frame on top of its sender's volume: a voice that
/// enters or leaves the mix fades in or out over one frame.
#[derive(Clone, Copy, PartialEq)]
struct Ramp(f32, f32);

const STEADY: Ramp = Ramp(1.0, 1.0);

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
            mixed: Vec::new(),
            left_out: Vec::new(),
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
        self.mix_ramped(
            frames
                .into_iter()
                .map(|(sender, frame)| (sender, frame, STEADY)),
            stream,
            sounds,
        )
    }

    /// [`Self::mix_with_sounds`] over at most [`MAX_MIXED_VOICES`] of `voices`, as WebRTC's
    /// audio mixer picks them: voices `speaking` (anything but comfort noise) before the rest,
    /// louder before quieter. So peers who only send comfort noise never raise the noise floor
    /// of a call where enough people talk. A voice the pick moves into the mix fades in over
    /// its frame, and one it moves out plays one last frame fading out.
    pub fn mix_voices_with_sounds<'a>(
        &mut self,
        voices: impl IntoIterator<Item = (K, &'a [i16], bool)>,
        stream: Option<&'a [i16]>,
        sounds: impl IntoIterator<Item = (S, &'a [i16])>,
    ) -> Result<Option<Vec<i16>>, VoiceMediaError> {
        let mut voices = voices
            .into_iter()
            // A sender the listener has silenced (muted or at 0 %, and already faded out) takes
            // no slot: three loud muted peers must not push everyone else out of the top three.
            .filter(|(sender, _, _)| {
                self.peers
                    .get(sender)
                    .is_none_or(|peer| peer.target > 0.0 || peer.current > 0.0)
            })
            .map(|(sender, frame, speaking)| (sender, frame, speaking, energy(frame)))
            .collect::<Vec<_>>();
        voices.sort_unstable_by(|first, second| {
            second
                .2
                .cmp(&first.2)
                .then(second.3.cmp(&first.3))
                .then(first.0.cmp(&second.0))
        });
        let mixed = voices
            .iter()
            .take(MAX_MIXED_VOICES)
            .map(|voice| voice.0)
            .collect::<Vec<_>>();
        let left_out = voices
            .iter()
            .skip(MAX_MIXED_VOICES)
            .map(|voice| voice.0)
            .collect::<Vec<_>>();
        let previous_mixed = std::mem::replace(&mut self.mixed, mixed);
        let previous_left_out = std::mem::replace(&mut self.left_out, left_out);
        let frames = voices
            .iter()
            .filter_map(|(sender, frame, _, _)| {
                let ramp = if self.mixed.contains(sender) {
                    if previous_left_out.contains(sender) {
                        Ramp(0.0, 1.0)
                    } else {
                        STEADY
                    }
                } else if previous_mixed.contains(sender) {
                    Ramp(1.0, 0.0)
                } else {
                    return None;
                };
                Some((*sender, *frame, ramp))
            })
            .collect::<Vec<_>>();
        self.mix_ramped(frames, stream, sounds)
    }

    fn mix_ramped<'a>(
        &mut self,
        frames: impl IntoIterator<Item = (K, &'a [i16], Ramp)>,
        stream: Option<&'a [i16]>,
        sounds: impl IntoIterator<Item = (S, &'a [i16])>,
    ) -> Result<Option<Vec<i16>>, VoiceMediaError> {
        self.sum.fill(0);
        let mut contributors = 0_usize;
        for (sender, frame, ramp) in frames {
            if frame.len() != FRAME_SAMPLES_PER_CHANNEL {
                return Err(VoiceMediaError::MixFrameSize(frame.len()));
            }
            match self.peers.get_mut(&sender) {
                Some(peer) if ramp == STEADY => add_scaled(&mut self.sum, frame, peer),
                Some(peer) => {
                    add_ramped(
                        &mut self.sum,
                        frame,
                        peer.current * ramp.0,
                        peer.target * ramp.1,
                    );
                    peer.current = peer.target;
                }
                None if ramp == STEADY => add_plain(&mut self.sum, frame),
                None => add_ramped(&mut self.sum, frame, ramp.0, ramp.1),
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

/// A frame's energy, what the mix ranks voices by.
fn energy(frame: &[i16]) -> u64 {
    frame
        .iter()
        .map(|&sample| u64::from(sample.unsigned_abs()).pow(2))
        .sum()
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

    /// Review N1: at most three voices mix, speakers before comfort noise, louder first; a
    /// voice pushed out fades out over one last frame and one let back in fades in.
    #[test]
    fn only_the_three_loudest_speakers_mix_and_comfort_noise_fills_a_free_slot() {
        let level = |value: i16| [value; FRAME_SAMPLES_PER_CHANNEL];
        let (a, b, c, d) = (level(100), level(200), level(300), level(400));
        let noise = level(1_000);
        let mut mixer = VoiceMixer::<u8, u16>::new_with_sounds();
        let last = |mix: Option<Vec<i16>>| *mix.unwrap().last().unwrap();
        let first = |mix: &[i16]| mix[0];

        // Four speakers and a loud comfort noise: the three loudest speakers.
        let voices = [
            (1, a.as_slice(), true),
            (2, b.as_slice(), true),
            (3, c.as_slice(), true),
            (4, d.as_slice(), true),
            (5, noise.as_slice(), false),
        ];
        let mix = mixer
            .mix_voices_with_sounds(voices, None, std::iter::empty())
            .unwrap();
        assert_eq!(last(mix), 200 + 300 + 400);

        // Speaker 4 falls silent to comfort noise: 1 takes its slot, fading in, and 4 is out.
        let voices = [
            (1, a.as_slice(), true),
            (2, b.as_slice(), true),
            (3, c.as_slice(), true),
            (4, noise.as_slice(), false),
        ];
        let mix = mixer
            .mix_voices_with_sounds(voices, None, std::iter::empty())
            .unwrap()
            .unwrap();
        // The first sample: 2 and 3 steady, 4's comfort noise fading out from full, 1 fading in
        // from nothing.
        assert!((i32::from(first(&mix)) - (200 + 300 + 1_000)).abs() <= 2);
        assert_eq!(*mix.last().unwrap(), 100 + 200 + 300);

        // Two speakers: the louder comfort noise fills the third slot.
        let (quiet_noise, louder_noise) = (level(50), level(60));
        let voices = [
            (1, a.as_slice(), true),
            (2, b.as_slice(), true),
            (4, quiet_noise.as_slice(), false),
            (5, louder_noise.as_slice(), false),
        ];
        let mix = mixer
            .mix_voices_with_sounds(voices, None, std::iter::empty())
            .unwrap();
        // 3 left without a frame; 5, the louder comfort noise, takes the free slot and 4 stays
        // out.
        assert_eq!(last(mix), 100 + 200 + 60);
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

    /// MEDIA-H1: a voice the listener silenced takes no mix slot.
    #[test]
    fn locally_muted_voices_do_not_take_mix_slots() {
        let level = |value: i16| [value; FRAME_SAMPLES_PER_CHANNEL];
        let (quiet, loud) = (level(100), level(4_000));
        let mut mixer = VoiceMixer::<u8, u16>::new_with_sounds();
        for troll in [2, 3, 4] {
            mixer.set_volume(
                troll,
                PeerVolume {
                    gain_percent: 100,
                    muted: true,
                },
            );
        }
        let voices = [
            (1, quiet.as_slice(), true),
            (2, loud.as_slice(), true),
            (3, loud.as_slice(), true),
            (4, loud.as_slice(), true),
        ];
        let mix = mixer
            .mix_voices_with_sounds(voices, None, std::iter::empty())
            .unwrap()
            .unwrap();
        assert_eq!(*mix.last().unwrap(), 100, "the only audible voice must be in the mix");
    }
}
