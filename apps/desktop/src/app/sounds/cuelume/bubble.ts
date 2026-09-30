// The `bubble` theme (cuelume 0.2.4, MIT, (c) 2026 Daniel Belyi; see `recipes.ts`): the same cues
// made of water. Playful, and the only theme whose tones slide. Every cue is its own gesture and
// one sound: a knock for tap, a drip for select, a cork for toggle, a balloon for open, a gulp
// for close. Outcomes say what they mean in one glide: success rises, error sinks, warning stays
// level. Levels match the default theme on the loudest 30 ms.

import {
  LANDED,
  knock,
  type NoiseLayer,
  type Theme,
  type ToneLayer,
  type Variation,
} from "./recipes";

/** A sine that slides from `from` to `to` Hz in `time` seconds. */
const slide = (
  from: number,
  to: number,
  time: number,
  decay: number,
  peak: number,
  more: Partial<ToneLayer> = {},
): ToneLayer => ({
  kind: "tone",
  waveform: "sine",
  frequency: from,
  glideTo: to,
  glideTime: time,
  attack: 0.002,
  decay,
  peak,
  ...more,
});

/** A bubble surfacing: a sine that rises by half in 40 ms. */
const bloop = (frequency: number, decay: number, peak: number, more: Partial<ToneLayer> = {}) =>
  slide(frequency, frequency * 1.5, 0.04, decay, peak, more);

/** A drop falling from a tap: a quick flick upward, done in 12 ms. */
const drip = (frequency: number, decay: number, peak: number, more: Partial<ToneLayer> = {}) =>
  slide(frequency, frequency * 1.5, 0.012, decay, peak, { attack: 0.001, ...more });

/** A bubble bursting: 3 ms of low-passed noise. */
const pop = (filterFrequency: number, peak: number, more: Partial<NoiseLayer> = {}): NoiseLayer => ({
  kind: "noise",
  filterType: "lowpass",
  filterFrequency,
  filterQ: 0.9,
  attack: 0.001,
  decay: 0.003,
  peak,
  ...more,
});

/** Input and surface cues: no two plays match. */
const LIVELY: Variation = { pitch: 0.06, level: 0.1 };
/** Outcome cues vary in level only, so a rise stays a rise and a level note stays level. */
const STEADY: Variation = { pitch: 0, level: 0.08 };

export const BUBBLE_THEME: Theme = {
  /** A keycap landing on water: a soft knock that blooms into a small bubble. */
  tap: {
    masterGain: 0.349,
    layers: [
      knock(300, 0.02, 0.06),
      bloop(600, 0.035, 0.014, { attack: 0.012 }),
      knock(600, 0.012, 0.015, { from: "normal" }),
      knock(150, 0.035, 0.05, { from: "strong" }),
    ],
    vary: { pitch: 0.08, level: 0.1 },
  },
  /** A drip: the only quick flick upward. A later option drips higher, an earlier one lower. */
  select: {
    masterGain: 0.278,
    layers: [
      drip(700, 0.025, 0.05),
      pop(3000, 0.075, { from: "normal" }),
      bloop(350, 0.05, 0.03, { from: "strong" }),
    ],
    vary: { pitch: 0.03, level: 0.1 },
  },
  /** A cork: a soft thup as the air rushes up an octave. Switching off sinks it. */
  toggle: {
    masterGain: 0.153,
    layers: [
      {
        kind: "noise",
        filterType: "lowpass",
        filterFrequency: 900,
        filterQ: 0.9,
        attack: 0.001,
        decay: 0.008,
        peak: 0.12,
      },
      slide(330, 660, 0.06, 0.07, 0.045, { attack: 0.003 }),
      slide(990, 1485, 0.02, 0.03, 0.01, { from: "normal", attack: 0.03 }),
      slide(165, 330, 0.06, 0.08, 0.03, { from: "strong" }),
    ],
    vary: { pitch: 0.04, level: 0.1 },
  },
  /** A balloon filling: one slow swell that rises a ninth. */
  open: {
    masterGain: 0.211,
    layers: [
      slide(220, 520, 0.14, 0.06, 0.04, { attack: 0.1 }),
      slide(330, 780, 0.14, 0.06, 0.012, { from: "normal", attack: 0.1 }),
      slide(110, 260, 0.14, 0.08, 0.03, { from: "strong", attack: 0.1 }),
    ],
    vary: LIVELY,
  },
  /** A gulp: one fast fall. */
  close: {
    masterGain: 0.28,
    layers: [
      slide(700, 220, 0.07, 0.08, 0.045, { attack: 0.004 }),
      pop(1200, 0.06, { from: "normal" }),
      slide(350, 110, 0.07, 0.1, 0.03, { from: "strong", attack: 0.004 }),
    ],
    vary: LIVELY,
  },
  /** One bubble rising a fifth, C to G, in a small room. */
  success: {
    masterGain: 0.48,
    layers: [
      slide(523.25, 783.99, 0.08, 0.28, 0.04, { attack: 0.003 }),
      slide(1046.5, 1567.98, 0.08, 0.08, 0.01, { from: "normal", attack: 0.003 }),
      slide(261.63, 392, 0.08, 0.3, 0.02, { from: "strong", attack: 0.003 }),
    ],
    room: LANDED,
    vary: STEADY,
  },
  /** One bubble sinking a fourth, F to C: a soft "uh-oh". */
  error: {
    masterGain: 0.42,
    layers: [
      slide(349.23, 261.63, 0.14, 0.2, 0.045, { attack: 0.004 }),
      pop(900, 0.12, { from: "normal" }),
      knock(147, 0.05, 0.05, { from: "strong" }),
    ],
    vary: STEADY,
  },
  /** A zip: one bubble shooting up through fizz. Going back, it dives. */
  navigate: {
    masterGain: 0.406,
    layers: [
      slide(300, 1500, 0.09, 0.08, 0.035, { attack: 0.01 }),
      {
        from: "normal",
        kind: "noise",
        filterType: "bandpass",
        filterFrequency: 1500,
        glideTo: 3000,
        glideTime: 0.09,
        filterQ: 1,
        attack: 0.02,
        decay: 0.07,
        peak: 0.05,
      },
      slide(150, 600, 0.1, 0.1, 0.025, { from: "strong", attack: 0.01 }),
    ],
    vary: LIVELY,
  },
  /** One round note with a small wobble, settling where it started: level. */
  warning: {
    masterGain: 0.468,
    layers: [
      slide(500, 440, 0.05, 0.16, 0.045),
      pop(1800, 0.09, { from: "normal" }),
      { from: "strong", kind: "tone", waveform: "sine", frequency: 220, attack: 0.003, decay: 0.18, peak: 0.025 },
    ],
    vary: STEADY,
  },
  /** A drop into water: the plip and the round bubble it leaves, one sound, in a small room. */
  ready: {
    masterGain: 0.477,
    layers: [
      slide(1400, 700, 0.012, 0.02, 0.03, { attack: 0.001 }),
      slide(392, 587.33, 0.06, 0.25, 0.04, { attack: 0.012 }),
      pop(2000, 0.03, { from: "normal" }),
      slide(196, 294, 0.08, 0.3, 0.02, { from: "strong", attack: 0.012 }),
    ],
    room: LANDED,
    vary: STEADY,
  },
};
