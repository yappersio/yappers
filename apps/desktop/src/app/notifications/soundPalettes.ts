// The notification sounds' scores (plan slice T5): one small palette per look, eight sounds each,
// as data a renderer turns into WebAudio nodes (`notificationSounds.ts`). Nothing is a file; every
// sound is a few tones and ticks synthesized on the spot. Each palette keeps its look's character:
//   sky      Open Sky      glass bells: sine notes with a soft octave partial
//   night    Night Transit station chimes: mellow triangle notes, lower and slower
//   lens     Aperture      a shutter click, a soft thunk and a focus-confirmation beep
//   horizon  Horizon       sonar pings that fade into echoes, like beacons on the horizon
//   pixel    Pixel City    8-bit square-wave blips and arpeggios
//   relay    Relay         signal beeps, saw and square, with a door latch for voice
// Peaks are kept low (a sound is a cue, not an alert); the player scales them by the volume.
// The last two are a call's: `ring` is what rings for a call that comes in and `ringback` what the
// caller hears while the other side rings. Each is one phrase of under two seconds that the call
// repeats (`dmCallAlerts.ts`) until the call is answered or ends.

import type { ExperienceId } from "../../shared/theme/experiences";

export const SOUND_KINDS = [
  "message",
  "mention",
  "direct",
  "friendRequest",
  "voiceJoin",
  "voiceLeave",
  "ring",
  "ringback",
] as const;

export type SoundKind = (typeof SOUND_KINDS)[number];

export type ToneWave = "sine" | "triangle" | "square" | "sawtooth";

/** One pitched note. */
export interface Tone {
  kind: "tone";
  /** Seconds after the sound starts. */
  at: number;
  /** Hz. */
  freq: number;
  /** The pitch (Hz) the note glides to over its length, when it glides. */
  glideTo?: number;
  /** Seconds. */
  dur: number;
  wave: ToneWave;
  /** Peak gain, 0 to 1. */
  peak: number;
  /** Seconds to rise to the peak; a hard 2 ms when left out. */
  attack?: number;
  /** A softer partial an octave up, as a share of the peak: glass and bells. */
  partial?: number;
  /** A low-pass at this cutoff (Hz), to take the edge off square and saw waves. */
  lowpass?: number;
}

/** A short burst of band-passed noise: a click or a latch. */
export interface Tick {
  kind: "tick";
  at: number;
  dur: number;
  /** The band's centre (Hz). */
  band: number;
  peak: number;
}

export type SoundVoice = Tone | Tick;

export type Palette = Record<SoundKind, readonly SoundVoice[]>;

const NOTE = {
  E4: 329.63,
  G4: 392,
  A4: 440,
  B4: 493.88,
  C5: 523.25,
  D5: 587.33,
  E5: 659.25,
  G5: 783.99,
  A5: 880,
  B5: 987.77,
  C6: 1046.5,
  D6: 1174.66,
  E6: 1318.51,
  G6: 1567.98,
} as const;

function tone(
  at: number,
  freq: number,
  dur: number,
  wave: ToneWave,
  peak: number,
  extra: Partial<Omit<Tone, "kind" | "at" | "freq" | "dur" | "wave" | "peak">> = {},
): Tone {
  return { kind: "tone", at, freq, dur, wave, peak, ...extra };
}

function tick(at: number, dur: number, band: number, peak: number): Tick {
  return { kind: "tick", at, dur, band, peak };
}

/** Repeats the voices `repeats` more times, `delay` seconds apart, each time `decay` as loud. */
function withEcho(
  voices: readonly SoundVoice[],
  delay: number,
  repeats: number,
  decay: number,
): SoundVoice[] {
  const out: SoundVoice[] = [...voices];
  for (let step = 1; step <= repeats; step += 1) {
    for (const voice of voices) {
      out.push({ ...voice, at: voice.at + delay * step, peak: voice.peak * decay ** step });
    }
  }
  return out;
}

/** The voices once more, `delay` seconds later: a call's ring is one phrase said twice. */
function twice(voices: readonly SoundVoice[], delay: number): SoundVoice[] {
  return [...voices, ...voices.map((voice) => ({ ...voice, at: voice.at + delay }))];
}

// Open Sky: glass.
const glass = (at: number, freq: number, dur: number, peak = 0.42) =>
  tone(at, freq, dur, "sine", peak, { attack: 0.004, partial: 0.28 });

const SKY_RING = [glass(0, NOTE.G5, 0.34), glass(0.12, NOTE.C6, 0.34), glass(0.24, NOTE.E6, 0.5)];

const SKY: Palette = {
  message: [glass(0, NOTE.G5, 0.34), glass(0.1, NOTE.D6, 0.5)],
  mention: [glass(0, NOTE.C6, 0.4), glass(0.08, NOTE.E6, 0.4), glass(0.16, NOTE.G6, 0.55)],
  direct: [glass(0, NOTE.D6, 0.34), glass(0.12, NOTE.A5, 0.55)],
  friendRequest: [
    tone(0, 660, 0.24, "sine", 0.4, { attack: 0.01, glideTo: 990, partial: 0.2 }),
    glass(0.2, NOTE.E6, 0.5),
  ],
  voiceJoin: [glass(0, NOTE.C5, 0.24, 0.32), glass(0.09, NOTE.G5, 0.32, 0.32)],
  voiceLeave: [glass(0, NOTE.G5, 0.24, 0.32), glass(0.09, NOTE.C5, 0.32, 0.32)],
  ring: twice(SKY_RING, 0.85),
  ringback: [glass(0, NOTE.G5, 0.7, 0.26), glass(0.5, NOTE.G5, 0.7, 0.2)],
};

// Night Transit: station chimes.
const chime = (at: number, freq: number, dur: number, peak = 0.4) =>
  tone(at, freq, dur, "triangle", peak, { attack: 0.008, partial: 0.12 });

const NIGHT_RING = [chime(0, NOTE.E5, 0.5), chime(0.2, NOTE.B4, 0.5), chime(0.4, NOTE.E5, 0.6)];

const NIGHT: Palette = {
  message: [chime(0, NOTE.E5, 0.55), chime(0.16, NOTE.A4, 0.75)],
  mention: [chime(0, NOTE.A4, 0.4), chime(0.13, NOTE.E5, 0.4), chime(0.26, NOTE.A5, 0.7)],
  direct: [chime(0, NOTE.B4, 0.45), chime(0.14, NOTE.E5, 0.7)],
  friendRequest: [
    chime(0, NOTE.E5, 0.35),
    chime(0.12, NOTE.B5, 0.35),
    chime(0.24, NOTE.E6, 0.6, 0.3),
  ],
  voiceJoin: [chime(0, NOTE.A4, 0.2, 0.3), chime(0.08, NOTE.E5, 0.3, 0.3)],
  voiceLeave: [chime(0, NOTE.E5, 0.2, 0.3), chime(0.08, NOTE.A4, 0.3, 0.3)],
  ring: twice(NIGHT_RING, 0.9),
  ringback: [chime(0, NOTE.A4, 0.9, 0.28), chime(0.6, NOTE.A4, 0.9, 0.22)],
};

// Aperture: a shutter, a thunk and the focus beep.
const beep = (at: number, freq: number, dur: number, peak = 0.28) =>
  tone(at, freq, dur, "sine", peak, { attack: 0.002 });
const shutter = (at: number, band = 3400, peak = 0.55) => tick(at, 0.035, band, peak);

const LENS_RING = [
  shutter(0),
  tone(0.05, 880, 0.18, "sine", 0.32, { attack: 0.002 }),
  beep(0.3, 1320, 0.18, 0.3),
];

const LENS: Palette = {
  message: [
    shutter(0),
    tone(0.03, 190, 0.09, "sine", 0.5, { attack: 0.002 }),
    beep(0.09, 1800, 0.05),
  ],
  mention: [shutter(0), beep(0.06, 2200, 0.05), beep(0.14, 2200, 0.05), beep(0.22, 2900, 0.09)],
  direct: [shutter(0), beep(0.06, 1600, 0.2, 0.3)],
  friendRequest: [
    shutter(0),
    tone(0.05, 1200, 0.16, "sine", 0.3, { attack: 0.002, glideTo: 2000 }),
    shutter(0.24, 4200, 0.4),
  ],
  voiceJoin: [shutter(0), tone(0.04, 1400, 0.1, "sine", 0.26, { attack: 0.002, glideTo: 1900 })],
  voiceLeave: [
    tone(0, 1900, 0.1, "sine", 0.26, { attack: 0.002, glideTo: 1400 }),
    shutter(0.11, 2600),
  ],
  ring: twice(LENS_RING, 0.9),
  ringback: [shutter(0, 3000, 0.4), tone(0.05, 1100, 0.5, "sine", 0.22, { attack: 0.004 })],
};

// Horizon: sonar pings, each fading into echoes.
const ping = (at: number, freq: number, dur = 0.5, peak = 0.4) =>
  tone(at, freq, dur, "sine", peak, { attack: 0.03 });
const echoed = (voices: readonly SoundVoice[]) => withEcho(voices, 0.26, 3, 0.4);

const HORIZON: Palette = {
  message: echoed([ping(0, NOTE.E4)]),
  mention: echoed([ping(0, NOTE.E4), ping(0.2, NOTE.B4)]),
  direct: echoed([ping(0, NOTE.G4), ping(0.22, NOTE.D5)]),
  friendRequest: echoed([
    tone(0, 196, 0.5, "sine", 0.4, { attack: 0.04, glideTo: 392, partial: 0.2 }),
  ]),
  voiceJoin: [tone(0, 220, 0.3, "sine", 0.3, { attack: 0.03, glideTo: 330 })],
  voiceLeave: [tone(0, 330, 0.3, "sine", 0.3, { attack: 0.03, glideTo: 220 })],
  ring: echoed([ping(0, NOTE.D5), ping(0.3, NOTE.A4)]),
  ringback: [tone(0, 330, 0.9, "sine", 0.26, { attack: 0.08, glideTo: 300 })],
};

// Pixel City: chiptune.
const blip = (at: number, freq: number, dur = 0.07, peak = 0.22) =>
  tone(at, freq, dur, "square", peak, { attack: 0.001, lowpass: 5200 });

const PIXEL_RING = [
  blip(0, NOTE.G5),
  blip(0.1, NOTE.E5),
  blip(0.2, NOTE.G5),
  blip(0.3, NOTE.C6, 0.2),
];

const PIXEL: Palette = {
  message: [blip(0, NOTE.E5), blip(0.07, NOTE.A5, 0.1)],
  mention: [blip(0, NOTE.C5), blip(0.06, NOTE.E5), blip(0.12, NOTE.G5), blip(0.18, NOTE.C6, 0.16)],
  direct: [blip(0, NOTE.B5, 0.06), blip(0.06, NOTE.E6, 0.26)],
  friendRequest: [
    blip(0, NOTE.G5),
    blip(0.07, NOTE.B5),
    blip(0.14, NOTE.D6),
    blip(0.21, NOTE.G6, 0.2),
  ],
  voiceJoin: [tone(0, 300, 0.12, "square", 0.2, { attack: 0.001, glideTo: 600, lowpass: 4000 })],
  voiceLeave: [tone(0, 600, 0.12, "square", 0.2, { attack: 0.001, glideTo: 300, lowpass: 4000 })],
  ring: twice(PIXEL_RING, 0.9),
  ringback: [blip(0, NOTE.G5, 0.12, 0.18), blip(0.18, NOTE.G5, 0.12, 0.18)],
};

// Relay: signal beeps and door latches.
const signal = (at: number, freq: number, dur = 0.07, peak = 0.2, wave: ToneWave = "sawtooth") =>
  tone(at, freq, dur, wave, peak, { attack: 0.002, lowpass: 2600 });

const RELAY_RING = [
  tick(0, 0.02, 1200, 0.35),
  signal(0.02, 660, 0.12),
  signal(0.18, 880, 0.12),
  signal(0.34, 660, 0.12),
];

const RELAY: Palette = {
  message: [signal(0, 880, 0.06, 0.2, "square"), signal(0.11, 880, 0.06, 0.2, "square")],
  mention: [signal(0, 660), signal(0.09, 880), signal(0.18, 1320, 0.14)],
  direct: [tick(0, 0.02, 900, 0.4), signal(0.01, 1000, 0.16)],
  friendRequest: [
    tone(0, 500, 0.2, "sawtooth", 0.22, { attack: 0.002, glideTo: 1000, lowpass: 2600 }),
    signal(0.22, 1000, 0.08),
  ],
  voiceJoin: [tick(0, 0.09, 1600, 0.3), signal(0.04, 660, 0.1)],
  voiceLeave: [tone(0, 120, 0.1, "sine", 0.45, { attack: 0.002 }), signal(0.05, 440, 0.1)],
  ring: twice(RELAY_RING, 0.9),
  ringback: [signal(0, 440, 0.4, 0.16, "square"), signal(0.6, 440, 0.4, 0.14, "square")],
};

/** Every look's palette, by experience (a look's light and dark schemes share one). */
export const SOUND_PALETTES: Readonly<Record<ExperienceId, Palette>> = {
  sky: SKY,
  night: NIGHT,
  lens: LENS,
  horizon: HORIZON,
  pixel: PIXEL,
  relay: RELAY,
  terminal: SOUND_KINDS.reduce((palette, kind) => ({
    ...palette, [kind]: LENS[kind].map(note => ({ ...note, peak: note.peak * .8 })),
  }), LENS),
};
