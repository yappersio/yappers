// Night Transit curves and timings (design-system 4.2 "Ring flight", ported
// from the concept mockup's `Portal.set(p)` and its CSS). The mockup drives
// every layer from one progress value p (0 to 1 over 1100 ms); here each
// layer's function of p is sampled into WAAPI keyframes (33 offsets, linear
// between them), split at `revealAt` into phase A and phase B. Raw
// durations and easings are allowed in this module (plan 6.6).

import { sampleCurve } from "../../../ui/motion/sampleCurve";

/** The mockup's `--dur-portal` and its phases (4.2: coverAt 560, revealAt 880). */
export const RING_FLIGHT = { duration: 1100, coverAt: 560, revealAt: 880 } as const;
/** The quick variant (4.2): lens and ring grow to 280, cover at 120. */
export const RING_QUICK = { duration: 440, coverAt: 120, revealAt: 280 } as const;

export interface PhaseTiming {
  duration: number;
  coverAt: number;
  revealAt: number;
}

/**
 * The windows every layer of a ring flight runs in (ms from each phase's own
 * start): phase A's layers run to `revealAt` and hold, the old panels are
 * gone by `coverAt`, and phase B's layers run to `duration`.
 */
export function phaseWindows(timing: PhaseTiming): { a: number; regionsOut: number; b: number; progressA: number } {
  return {
    a: timing.revealAt,
    regionsOut: timing.coverAt,
    b: timing.duration - timing.revealAt,
    progressA: timing.revealAt / timing.duration,
  };
}

/** Samples per sampled curve (design-system 4 notation). */
export const SAMPLES = 33;

export const clamp01 = (x: number): number => Math.max(0, Math.min(1, x));
export const lerp = (a: number, b: number, t: number): number => a + (b - a) * t;
/** The mockup's `smooth(a, b, x)`: a smoothstep from a to b. */
export function smooth(a: number, b: number, x: number): number {
  const t = clamp01((x - a) / (b - a));
  return t * t * (3 - 2 * t);
}
export const easeOutCubic = (t: number): number => 1 - (1 - t) ** 3;
export const easeInOutCubic = (t: number): number => (t < 0.5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2);
export const easeInCubic = (t: number): number => t * t * t;

/** The ring's radius at p for a given end radius (the mockup's `14 + 1286 p^2.27` at 1440 x 900). */
export function ringRadius(p: number, rEnd: number): number {
  return 14 + (rEnd - 14) * p ** 2.27;
}

/** The ring centre's travel from the activated item to `c1` (ease-out cubic over p 0 to 0.46). */
export function ringTravel(p: number): number {
  return easeOutCubic(clamp01(p / 0.46));
}

/** World A's zoom toward the camera. */
export const worldZoom = (p: number): number => 1 + 0.9 * p ** 1.7;
/** World A's dim (the mockup's brightness 1 to 0.7; here a black overlay 0 to 0.3). */
export const worldDim = (p: number): number => 0.3 * smooth(0, 0.6, p);
/** World A's blurred copy (the mockup's live blur 0 to 4.5 px; here the copy's opacity). */
export const worldBlur = (p: number): number => smooth(0, 0.6, p);
/** The zoom-blur ghosts' opacity envelope. */
export const ghostEnvelope = (p: number): number => smooth(0.04, 0.38, p) * (1 - smooth(0.8, 0.95, p));
/** The vignette (the mockup's `portal__tint`). */
export const tintOpacity = (p: number): number => smooth(0, 0.4, p);
/** The light streaks. */
export const streakOpacity = (p: number): number => smooth(0.1, 0.32, p) * (1 - smooth(0.8, 0.96, p));
export const streakScale = (p: number): number => 0.5 + 1.55 * p;
/** The ring's opacity. */
export const ringOpacity = (p: number): number => smooth(0, 0.05, p) * (1 - smooth(0.84, 0.97, p));
/** The landing flash: a triangle peaking at 0.3 at p 0.86. */
export const flashOpacity = (p: number): number => Math.max(0, 1 - Math.abs(p - 0.86) / 0.07) * 0.3;
/** The caption. */
export const captionOpacity = (p: number): number => smooth(0.16, 0.3, p) * (1 - smooth(0.6, 0.7, p));
/** The lens content's zoom: 1.4 down to 1. */
export const lensZoom = (p: number): number => 1 + 0.4 * (1 - smooth(0.22, 1, p));
/** The lens focus drift: 1 at the ring centre, 0 at the destination landmark. */
export const lensFocus = (p: number): number => 1 - smooth(0.5, 1, p);
/** The train light on the route bar. */
export const trainOpacity = (p: number): number => smooth(0, 0.06, p) * (1 - smooth(0.9, 1, p));
export const trainTravel = (p: number): number => easeInOutCubic(clamp01(p / 0.85));

/**
 * `f` sampled over the progress window [p0, p1] of the timeline: `SAMPLES`
 * values, the first at p0 and the last at p1.
 */
export function sampleWindow(f: (p: number) => number, p0: number, p1: number): number[] {
  return sampleCurve((t) => f(lerp(p0, p1, t)), SAMPLES);
}

/** Loop and ambient timings (the mockup's CSS). */
export const NIGHT_LOOPS = {
  /** `--dur-drift`: the world drift, alternating. */
  drift: 48_000,
  /** `.place__beacon`: the aircraft beacons. */
  beacon: 2_600,
  beaconStagger: 430,
  /** A beacon's one blink every 10 s under `ambient: low` (5.4). */
  beaconSlow: 10_000,
  /** `.stn__halo`: the active station's conic halo. */
  halo: 3_600,
  /** `.seg::after`: the little trains between stations. */
  segTrain: 9_000,
  segStagger: 1_900,
  /** The ring's children (4.2 loop rows). */
  ringTicks: 16_000,
  ringSweep: 2_800,
  ringCounterSweep: 4_200,
  /** `.lines__train`, per 420 px of rail, plus a base. */
  railTrainBase: 900,
  railTrainPer420: 1_000,
  /** The arrival sweep and edge (4.2 Arrival). */
  arrivalSweep: 1_200,
  arrivalSweepDelay: 120,
  arrivalEdge: 1_800,
  arrivalEdgeDelay: 100,
  /** The delivery tick flip. */
  tickFlip: 700,
  /** The switch accent budget (2.10). */
  switchAccent: 560,
  /** The speaking ring (`--dur-breathe`) and its ripples. */
  breathe: 1_800,
  ripple: 2_400,
  /** A station moving to its new place after a badge came or went (the spring's settle time). */
  stationShift: 590,
  /** A new world fading in outside a portal (the mockup's reduced-motion cross-fade). */
  worldFade: 280,
  /** The peek's circular reveal (`--dur-slow`). */
  peekReveal: 420,
  /** The Home hero's lit windows (4.2.1): one flip per period, staggered. */
  twinkle: 3_200,
  twinkleStagger: 530,
  /** Netmap pulses (4.2 Link map). */
  pulseBase: 2_600,
  pulseStep: 700,
} as const;

/** The mockup's curves (`--ease-out`, `--ease-in-out`, `--ease-spring`). */
export const NIGHT_EASE = {
  out: "cubic-bezier(.16, 1, .3, 1)",
  inOut: "cubic-bezier(.65, 0, .35, 1)",
  spring: "cubic-bezier(.34, 1.4, .64, 1)",
  rail: "cubic-bezier(.45, 0, .2, 1)",
  breathe: "ease-in-out",
} as const;
