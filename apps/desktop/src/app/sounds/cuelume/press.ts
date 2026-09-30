// The `press` theme (cuelume 0.2.4, MIT, (c) 2026 Daniel Belyi; see `recipes.ts`): the same cues,
// each one press of a premium switch. A press clicks (a tight ring over a softer body, gone in
// about 5 ms) over the knock of what it moves. Outcomes are not touched, so they do not click:
// they are tap's warm note on its own, swelling in, with a chord that says what happened.
// Success is major and rings into a small room, error a low, spread minor over a soft thump,
// warning a plain fifth between them. Levels match the default theme on the loudest 30 ms.

import {
  LANDED,
  knock,
  type NoiseLayer,
  type Theme,
  type ToneLayer,
  type Variation,
} from "./recipes";

const A2 = 110;
const C3 = 130.81;
const G3 = 196;
const A3 = 220;
const C4 = 261.63;
const E4 = 329.63;
const G4 = 392;
const C5 = 523.25;
const E5 = 659.25;

/** How far below its ring a click's body sits. */
const CLICK_BODY = 0.675;

/** One resonance of a click: a narrow ring that dies in about 5 ms. */
const ring = (frequency: number, peak: number, more: Partial<NoiseLayer> = {}): NoiseLayer => ({
  kind: "noise",
  filterType: "bandpass",
  filterFrequency: frequency,
  filterQ: 8,
  attack: 0.001,
  decay: 0.006,
  peak,
  ...more,
});

/**
 * A click: a tight ring over a softer, wider body below it, so the energy spreads from 1.5 to
 * 5.5 kHz the way a real switch's does.
 */
const click = (frequency: number, peak: number, more: Partial<NoiseLayer> = {}): NoiseLayer[] => [
  ring(frequency, peak, more),
  ring(frequency * CLICK_BODY, peak * 0.5, { filterQ: 2, ...more }),
];

/** The press: a ring at 4 kHz. */
const press = (peak: number, more: Partial<NoiseLayer> = {}) => click(4000, peak, more);

/** Letting go: higher and quieter than the press. */
const release = (peak: number, more: Partial<NoiseLayer> = {}) => click(4800, peak, more);

/** A note starts 9% sharp for its first cycle. */
const STRIKE = 1.09;
/** How long a note takes to swell to its peak. */
const SWELL = 0.06;

/**
 * The press's voice: tap's body, and every outcome's. A deep note struck a little sharp and
 * settling within 15 ms, swelling in over SWELL (a short note over half its length, so it never
 * swells after it starts to fade). The octave carries it on small speakers; faint third and
 * fourth partials give it an edge that subtle leaves out.
 */
function note(frequency: number, decay: number, peak: number): ToneLayer[] {
  const attack = Math.min(SWELL, decay / 2);
  const partial = (multiple: number, length: number, level: number, from?: "normal"): ToneLayer => ({
    kind: "tone",
    waveform: "sine",
    frequency: frequency * multiple * STRIKE,
    glideTo: frequency * multiple,
    glideTime: 0.015,
    attack,
    decay: decay * length,
    peak: peak * level,
    ...(from ? { from } : {}),
  });
  return [partial(1, 1, 1), partial(2, 0.8, 0.4), partial(3, 0.5, 0.05, "normal"), partial(4, 0.4, 0.08, "normal")];
}

/** A sub an octave below a note, half its level: only strong reaches down to it. */
const sub = (frequency: number, decay: number, peak: number): ToneLayer => ({
  from: "strong",
  kind: "tone",
  waveform: "sine",
  frequency: frequency / 2,
  attack: Math.min(SWELL, decay / 2),
  decay,
  peak: peak / 2,
});

/** Air moved by the part: filtered noise that sweeps from `from` to `to` Hz. Heard with the click, never after it. */
const air = (
  from: number,
  to: number,
  decay: number,
  peak: number,
  more: Partial<NoiseLayer> = {},
): NoiseLayer => ({
  kind: "noise",
  filterType: "bandpass",
  filterFrequency: from,
  glideTo: to,
  glideTime: decay,
  filterQ: 1.5,
  attack: 0.008,
  decay,
  peak,
  ...more,
});

/** A dull thud under the click: the part hitting its stop. */
const thud = (frequency: number, decay: number, peak: number, more: Partial<NoiseLayer> = {}): NoiseLayer => ({
  kind: "noise",
  filterType: "lowpass",
  filterFrequency: frequency,
  filterQ: 0.7,
  attack: 0.001,
  decay,
  peak,
  ...more,
});

const STEADY: Variation = { pitch: 0, level: 0.08 };

export const PRESS_THEME: Theme = {
  /** One press and the pad's deep note under it: the model every other cue varies. */
  tap: {
    masterGain: 0.05,
    layers: [...press(0.245), ...note(C3, 0.6, 0.12), sub(C3, 0.65, 0.12)],
    vary: STEADY,
  },
  /** A detent: only the light click of letting go, over a small, high knock. */
  select: {
    masterGain: 0.499,
    layers: [...release(0.12), knock(700, 0.015, 0.02), knock(350, 0.025, 0.02, { from: "strong" })],
    vary: { pitch: 0.02, level: 0.1 },
  },
  /** A switch thrown: the press and a firm mid knock, with the snap of the other contact. */
  toggle: {
    masterGain: 0.201,
    layers: [
      ...press(0.245),
      knock(330, 0.035, 0.05),
      ring(4800, 0.1, { from: "normal" }),
      knock(165, 0.045, 0.05, { from: "strong" }),
    ],
    vary: STEADY,
  },
  /** A latch letting go: the light click, a knock, and air drawn upward as the part lifts. */
  open: {
    masterGain: 0.525,
    layers: [
      ...release(0.15),
      knock(440, 0.03, 0.03),
      air(1600, 3200, 0.035, 0.1),
      thud(260, 0.04, 0.12, { from: "strong" }),
    ],
    vary: STEADY,
  },
  /** A lid shutting: a lower, duller click, air pushed out and down, and a low knock as it seats. */
  close: {
    masterGain: 0.281,
    layers: [
      ...click(3200, 0.204),
      knock(C3, 0.04, 0.06),
      air(1800, 700, 0.04, 0.1, { from: "normal" }),
      thud(180, 0.04, 0.2, { from: "strong" }),
    ],
    vary: STEADY,
  },
  /** No click: a C major chord spread wide, C, G and E, swelling in and ringing into a small room. */
  success: {
    masterGain: 0.139,
    layers: [...note(C4, 0.6, 0.072), ...note(G4, 0.6, 0.06), ...note(E5, 0.55, 0.045), sub(C4, 0.65, 0.072)],
    room: LANDED,
    vary: STEADY,
  },
  /** No click: a low A with the C an octave and a third above, minor and spread, over a soft thump. A calm refusal. */
  error: {
    masterGain: 0.109,
    layers: [
      ...note(A2, 0.24, 0.12),
      ...note(C5, 0.2, 0.04),
      {
        kind: "noise",
        filterType: "lowpass",
        filterFrequency: 200,
        filterQ: 0.7,
        attack: 0.01,
        decay: 0.06,
        peak: 0.2,
      },
      sub(A2 * 2, 0.26, 0.12),
    ],
    vary: STEADY,
  },
  /** A swipe: the light click with air sliding past it. Going back, the air falls. */
  navigate: {
    masterGain: 0.75,
    layers: [
      ...release(0.15),
      air(600, 1400, 0.09, 0.12, { filterQ: 1 }),
      knock(587.33, 0.015, 0.015, { from: "normal" }),
      thud(300, 0.05, 0.12, { from: "strong" }),
    ],
    vary: STEADY,
  },
  /** No click: a plain fifth, A and E, between success and error. Heads up, nothing broke. */
  warning: {
    masterGain: 0.114,
    layers: [...note(A3, 0.26, 0.096), ...note(E4, 0.24, 0.072), sub(A3, 0.28, 0.096)],
    vary: STEADY,
  },
  /** No click: one long, warm G below success, ringing into a small room. A result is there. */
  ready: {
    masterGain: 0.131,
    layers: [...note(G3, 0.7, 0.108), sub(G3, 0.75, 0.108)],
    room: LANDED,
    vary: STEADY,
  },
};
