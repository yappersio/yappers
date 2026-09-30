// The layer and recipe types, the helpers the recipes are built from, and the default theme's cues.
//
// Vendored from cuelume 0.2.4 (https://github.com/danielwh2/cuelume, MIT, (c) 2026 Daniel Belyi;
// the licence text is `CUELUME-MIT.txt` beside this file and in Settings > About), trimmed to the
// ten cues the app plays and the layer features they use, and ported to TypeScript. The recipes
// are cuelume's own numbers. Each cue names an interface job and is arranged for three
// emphases: a layer marked `from: "normal"` is ornament that subtle leaves out, and each cue has
// one layer only strong plays.

/** How much an action matters: subtle strips ornament, strong adds a layer of its own. */
export type Emphasis = "subtle" | "normal" | "strong";

/** The cues the app plays, each an interface job (see `../uiSounds.ts` for which event plays which). */
export type CueName =
  | "tap"
  | "select"
  | "toggle"
  | "open"
  | "close"
  | "success"
  | "warning"
  | "error"
  | "navigate"
  | "ready";

interface BaseLayer {
  /** Fade-in time, in seconds. */
  attack: number;
  /** Fade-out time, in seconds, starting right after the attack. */
  decay: number;
  /** Peak volume reached at the end of the attack. */
  peak: number;
  /** If set, the layer's pitch (a tone's frequency, a noise layer's filter) glides to this value. */
  glideTo?: number;
  /** How long the glide takes, in seconds. Defaults to attack + decay. */
  glideTime?: number;
  /** The lowest emphasis this layer plays at: unset plays at every level. */
  from?: "normal" | "strong";
}

/** A single note: the building block for chimes and pads. */
export interface ToneLayer extends BaseLayer {
  kind: "tone";
  waveform: OscillatorType;
  frequency: number;
}

/** Filtered noise: clicks, knocks and air. */
export interface NoiseLayer extends BaseLayer {
  kind: "noise";
  filterType: BiquadFilterType;
  filterFrequency: number;
  filterQ?: number;
}

export type SoundLayer = ToneLayer | NoiseLayer;

/** Per-play randomness, as fractions: each layer's pitch and level move by up to +/- these. */
export interface Variation {
  pitch: number;
  level: number;
}

export interface CueRecipe {
  masterGain: number;
  layers: SoundLayer[];
  /** How strongly the cue rings into the shared room, as a multiple of every cue's faint send. */
  room?: number;
  vary?: Variation;
}

/** A theme: the same cues in one material. */
export type Theme = Record<CueName, CueRecipe>;

/**
 * Success and ready ring into the room 6 dB more than the rest, about 16 dB under the sound
 * itself: a result lands in the space without sounding far.
 */
export const LANDED = 2;

/** How far sharp a knock is struck, and how fast it drops to its pitch. */
const KNOCK_DROP = 1.6;
const KNOCK_DROP_TIME = 0.018;

/**
 * A knock's body: a sine struck sharp that drops to `frequency` in 18 ms, the way a small hollow
 * part answers a tap. Heard as a soft "tok", never as a slide.
 */
export const knock = (
  frequency: number,
  decay: number,
  peak: number,
  more: Partial<ToneLayer> = {},
): ToneLayer => ({
  kind: "tone",
  waveform: "sine",
  frequency: frequency * KNOCK_DROP,
  glideTo: frequency,
  glideTime: KNOCK_DROP_TIME,
  attack: 0.001,
  decay,
  peak,
  ...more,
});

/** A struck object's modes as [ratio to the fundamental, level] pairs: real bars are inharmonic. */
type Material = readonly (readonly [ratio: number, level: number])[];

/** A free bar, glass or metal: modes at 1, 2.76 and 5.40 times the fundamental. */
export const BAR: Material = [
  [1, 1],
  [2.76, 0.3],
  [5.4, 0.1],
];

/** A marimba bar, undercut so its second mode sits at 3.99x. Rounder than a free bar. */
export const MALLET: Material = [
  [1, 1],
  [3.99, 0.2],
];

/** Modes above this are left out: the register ceiling every theme keeps. */
const MODE_CEILING = 5000;
/** A struck tone swells in over 3 ms: short enough to strike, long enough not to click. */
const STRIKE_ATTACK = 0.003;
/** No mode dies faster than this, or it stops being heard as a pitch. */
const SHORTEST_MODE = 0.015;

/**
 * A struck note: one sine per mode of `material`. Each mode dies in inverse proportion to its
 * pitch, so the highs go first as on any real bar. Upper modes are ornament that subtle leaves
 * out; `from` moves the whole note to a higher emphasis.
 */
export function struck(
  frequency: number,
  decay: number,
  peak: number,
  material: Material,
  { from }: { from?: "normal" | "strong" } = {},
): ToneLayer[] {
  return material
    .filter(([ratio]) => frequency * ratio <= MODE_CEILING)
    .map(([ratio, level], mode): ToneLayer => {
      const layerFrom = mode === 0 ? from : (from ?? "normal");
      return {
        kind: "tone",
        waveform: "sine",
        frequency: frequency * ratio,
        attack: STRIKE_ATTACK,
        decay: Math.max(SHORTEST_MODE, decay / ratio),
        peak: peak * level,
        ...(layerFrom ? { from: layerFrom } : {}),
      };
    });
}

/** Lowpass Q in dB that gives a flat, unresonant corner. Web Audio reads a lowpass Q in dB. */
const FLAT = -3;

/**
 * The mallet meeting the bar: 3 ms of noise, low-passed at the mallet's hardness. A soft felt
 * mallet sits near 1 kHz, a hard one near 3 kHz. It makes a chord a struck object.
 */
export const contact = (hardness: number, peak: number, more: Partial<NoiseLayer> = {}): NoiseLayer => ({
  kind: "noise",
  filterType: "lowpass",
  filterFrequency: hardness,
  filterQ: FLAT,
  attack: 0.001,
  decay: 0.003,
  peak,
  ...more,
});

// The default theme. Premium, not playful: clicks and knocks are filtered noise, tones are struck
// objects (a marimba bar for mallets, a free bar for glass), touched off by the mallet's
// `contact`. Chords are spread so no two notes rub, rooms are short enough to hear as space
// rather than echo, and nothing is centred above 5 kHz.
export const DEFAULT_THEME: Theme = {
  /** A small glassy tap: a nail's tick, a soft knock of body, then the glass ringing briefly. */
  tap: {
    masterGain: 0.39,
    layers: [
      {
        from: "normal",
        kind: "noise",
        filterType: "bandpass",
        filterFrequency: 4500,
        filterQ: 1.2,
        attack: 0.001,
        decay: 0.002,
        peak: 0.03,
      },
      { kind: "tone", waveform: "sine", frequency: 1174.66, attack: 0.001, decay: 0.128, peak: 0.0135 },
      { kind: "tone", waveform: "sine", frequency: 1180, attack: 0.001, decay: 0.104, peak: 0.008 },
      { kind: "tone", waveform: "sine", frequency: 3242, attack: 0.001, decay: 0.048, peak: 0.0055 },
      knock(300, 0.02, 0.02, { from: "normal" }),
      {
        from: "strong",
        kind: "tone",
        waveform: "sine",
        frequency: 587.33,
        attack: 0.002,
        decay: 0.16,
        peak: 0.009,
      },
      knock(150, 0.035, 0.014, { from: "strong" }),
    ],
    vary: { pitch: 0.012, level: 0.12 },
  },
  /** A crisp detent over a small wooden knock. */
  select: {
    masterGain: 0.306,
    layers: [
      {
        from: "normal",
        kind: "noise",
        filterType: "bandpass",
        filterFrequency: 2800,
        filterQ: 2.2,
        attack: 0.001,
        decay: 0.008,
        peak: 0.16,
      },
      knock(415, 0.016, 0.03),
      knock(208, 0.025, 0.025, { from: "strong" }),
    ],
  },
  /** A switch snapping over: one crisp click with a small knock of body. Switching off knocks upward. */
  toggle: {
    masterGain: 0.24,
    layers: [
      {
        kind: "noise",
        filterType: "bandpass",
        filterFrequency: 1830,
        filterQ: 1.6,
        attack: 0.001,
        decay: 0.016,
        peak: 0.12,
      },
      knock(330, 0.03, 0.045),
      {
        from: "normal",
        kind: "noise",
        filterType: "bandpass",
        filterFrequency: 3150,
        filterQ: 1.6,
        attack: 0.001,
        decay: 0.012,
        peak: 0.08,
      },
      knock(165, 0.03, 0.025, { from: "strong" }),
    ],
  },
  /** Air drawing upward with a light note swelling inside it: one breath as a panel opens. */
  open: {
    masterGain: 0.335,
    layers: [
      {
        kind: "noise",
        filterType: "bandpass",
        filterFrequency: 600,
        glideTo: 1500,
        glideTime: 0.1,
        filterQ: 1.4,
        attack: 0.05,
        decay: 0.06,
        peak: 0.168,
      },
      { kind: "tone", waveform: "sine", frequency: 659.25, attack: 0.05, decay: 0.12, peak: 0.015 },
      {
        from: "normal",
        kind: "tone",
        waveform: "sine",
        frequency: 1318.51,
        attack: 0.05,
        decay: 0.05,
        peak: 0.005,
      },
      {
        from: "strong",
        kind: "noise",
        filterType: "lowpass",
        filterFrequency: 250,
        filterQ: 0.7,
        attack: 0.04,
        decay: 0.08,
        peak: 0.12,
      },
    ],
  },
  /** The same air falling shut over a low, damped mallet note. */
  close: {
    masterGain: 0.258,
    layers: [
      {
        kind: "noise",
        filterType: "bandpass",
        filterFrequency: 1400,
        glideTo: 540,
        glideTime: 0.07,
        filterQ: 1.4,
        attack: 0.02,
        decay: 0.06,
        peak: 0.216,
      },
      { kind: "tone", waveform: "sine", frequency: 261.63, attack: 0.003, decay: 0.08, peak: 0.02 },
      {
        from: "normal",
        kind: "noise",
        filterType: "bandpass",
        filterFrequency: 350,
        filterQ: 2,
        attack: 0.001,
        decay: 0.03,
        peak: 0.2,
      },
      {
        from: "strong",
        kind: "noise",
        filterType: "bandpass",
        filterFrequency: 165,
        filterQ: 2,
        attack: 0.001,
        decay: 0.04,
        peak: 0.3,
      },
    ],
  },
  /** One soft mallet chord, C, G and E spread wide, struck with felt in a small room: a confirmed completion. */
  success: {
    masterGain: 0.566,
    layers: [
      contact(1500, 0.04),
      ...struck(523.25, 0.26, 0.022, MALLET),
      ...struck(783.99, 0.3, 0.02, MALLET),
      ...struck(1318.51, 0.24, 0.014, MALLET),
      ...struck(261.63, 0.36, 0.02, MALLET, { from: "strong" }),
    ],
    room: LANDED,
  },
  /** One muted low mallet chord, D with the F a tenth above, short: a calm, recoverable refusal. */
  error: {
    masterGain: 0.501,
    layers: [
      contact(900, 0.05),
      ...struck(293.66, 0.12, 0.04, MALLET),
      ...struck(698.46, 0.08, 0.018, MALLET),
      {
        from: "strong",
        kind: "noise",
        filterType: "bandpass",
        filterFrequency: 250,
        filterQ: 1.5,
        attack: 0.001,
        decay: 0.03,
        peak: 0.2,
      },
    ],
  },
  /** A soft whoosh whose air rises as it passes. */
  navigate: {
    masterGain: 0.322,
    layers: [
      {
        kind: "noise",
        filterType: "bandpass",
        filterFrequency: 400,
        glideTo: 1100,
        glideTime: 0.21,
        filterQ: 1.2,
        attack: 0.12,
        decay: 0.12,
        peak: 0.18,
      },
      {
        from: "normal",
        kind: "noise",
        filterType: "lowpass",
        filterFrequency: 540,
        filterQ: 0.7,
        attack: 0.09,
        decay: 0.096,
        peak: 0.045,
      },
      {
        from: "strong",
        kind: "noise",
        filterType: "lowpass",
        filterFrequency: 230,
        filterQ: 0.7,
        attack: 0.1,
        decay: 0.144,
        peak: 0.1,
      },
    ],
  },
  /** One mallet fifth, A and E, neither bright nor low: between success and error. */
  warning: {
    masterGain: 0.437,
    layers: [
      contact(1200, 0.04),
      ...struck(440, 0.14, 0.038, MALLET),
      ...struck(659.25, 0.12, 0.03, MALLET),
      ...struck(220, 0.2, 0.02, MALLET, { from: "strong" }),
    ],
  },
  /** One warm glass note, G, below success, in its small room: a result is there. */
  ready: {
    masterGain: 0.467,
    layers: [
      contact(1500, 0.02),
      ...struck(392, 0.4, 0.026, BAR),
      { kind: "tone", waveform: "sine", frequency: 393.2, attack: 0.003, decay: 0.32, peak: 0.012 },
      ...struck(196, 0.45, 0.016, BAR, { from: "strong" }),
    ],
    room: LANDED,
  },
};
