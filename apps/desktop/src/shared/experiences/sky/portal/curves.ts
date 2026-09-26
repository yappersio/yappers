// Open Sky's portal curves and timeline (design-system 4.1 "Iris in the
// clouds", ported from the mockup's `renderPortal(p)` over its 1100 ms
// timeline, docs/design/mockups/sky/index.html "PORTAL"). The mockup's
// fractions become milliseconds on the two-phase timeline: the iris opens
// over q = (t - 110) / 814, phase A ends at `revealAt` 814 (the mockup's
// P_SHEETS, 0.74 of 1100) and holds, phase B reveals the new regions with
// the soft spring and ends at 1454. Every non-cubic curve is evaluated here
// and sampled into 33-offset keyframe arrays (design-system 4, "Sampled").
// Raw durations are allowed in this module (plan 6.6).

/** The mockup's whole travel, the unit its fractions are measured in. */
export const MOCKUP_TRAVEL_MS = 1_100;

/** The full portal (design-system 4.1). */
export const SKY_TIMING = { coverAt: 264, revealAt: 814, duration: 1_454 } as const;
/** The quick portal (design-system 4.1). */
export const SKY_QUICK_TIMING = { coverAt: 140, revealAt: 300, duration: 480 } as const;
/** The video handoff (design-system 5.3.7, 4.1.1). */
export const SKY_HANDOFF_TIMING = { coverAt: 400, revealAt: 1_700, duration: 2_200 } as const;

/** Where the iris starts and completes, in ms (the mockup's P_IRIS0 0.1 and P_IRIS1 0.84). */
export const IRIS_START_MS = 110;
export const IRIS_END_MS = 924;
/** The iris's own progress q spans this many ms. */
export const IRIS_SPAN_MS = IRIS_END_MS - IRIS_START_MS;

/** The rim artwork's radius at scale 1 (`--portal-iris-r0`). */
export const RIM_R0 = 330;
/** The rim artwork's padding around that radius, and its full edge. */
export const RIM_PAD = 300;
export const RIM_SIZE = 2 * (RIM_R0 + RIM_PAD);

/** The veil's size and the old sheets' drop at the reference window (1440 x 900). */
export const VEIL_W = 2_600;
export const VEIL_H = 1_000;
export const REFERENCE = { w: 1_440, h: 900 } as const;

/** The new regions' staggered reveal offsets inside phase B (nav body, stage, context). */
export const REGION_STAGGER_MS = { nav: 0, stage: 40, context: 80 } as const;
/** Each region's reveal (the soft spring's own duration). */
export const REGION_REVEAL_MS = 560;

export function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value));
}

export function lerp(a: number, b: number, t: number): number {
  return a + (b - a) * t;
}

/** The mockup's easing functions. */
export const ease = {
  outCubic: (t: number) => 1 - Math.pow(1 - t, 3),
  outQuart: (t: number) => 1 - Math.pow(1 - t, 4),
  inOutCubic: (t: number) => (t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2),
  inOutSine: (t: number) => -(Math.cos(Math.PI * t) - 1) / 2,
} as const;

export interface HermiteKey {
  t: number;
  v: number;
  m: number;
}

/** A cubic Hermite spline through `keys` (value `v`, slope `m`), clamped to its ends. */
export function hermite(keys: readonly HermiteKey[], t: number): number {
  for (let index = 0; index < keys.length - 1; index += 1) {
    const a = keys[index];
    const b = keys[index + 1];
    if (t <= b.t) {
      const h = b.t - a.t;
      const s = (t - a.t) / h;
      const s2 = s * s;
      const s3 = s2 * s;
      return (
        (2 * s3 - 3 * s2 + 1) * a.v +
        (s3 - 2 * s2 + s) * h * a.m +
        (-2 * s3 + 3 * s2) * b.v +
        (s3 - s2) * h * b.m
      );
    }
  }
  return keys[keys.length - 1].v;
}

/** The iris radius at the reference window: it pops open, lingers, then rushes out past the corners. */
export const IRIS_KEYS: readonly HermiteKey[] = [
  { t: 0, v: 21, m: 1_600 },
  { t: 0.36, v: 340, m: 260 },
  { t: 0.62, v: 430, m: 600 },
  { t: 1, v: 1_500, m: 4_800 },
];

export function irisRadius(q: number): number {
  return hermite(IRIS_KEYS, clamp01(q));
}

/** The iris's own progress at `t` ms. */
export function irisQ(t: number): number {
  return clamp01((t - IRIS_START_MS) / IRIS_SPAN_MS);
}

/** Evaluates `fn` at `samples` evenly spaced points of [from, to] (the 33 offsets of a sampled keyframe array). */
export function sampleRange(from: number, to: number, fn: (t: number) => number, samples = 33): number[] {
  return Array.from({ length: samples }, (_, index) => fn(lerp(from, to, index / (samples - 1))));
}

/** The keyframe offsets of a sampled array: evenly spaced from 0 to 1. */
export function sampleOffsets(samples = 33): number[] {
  return Array.from({ length: samples }, (_, index) => index / (samples - 1));
}

/**
 * The iris centre at `q`: from the activated window (`origin`) to the focal
 * point (`focus`), in-out cubic over the first half of the opening.
 */
export function irisCentre(
  q: number,
  origin: { x: number; y: number },
  focus: { x: number; y: number },
): { x: number; y: number } {
  const t = ease.inOutCubic(clamp01(q / 0.5));
  return { x: lerp(origin.x, focus.x, t), y: lerp(origin.y, focus.y, t) };
}

/** The destination's settle zoom inside the iris: 1.22 to 1 (in-out sine over q). */
export function destinationZoom(q: number): number {
  return lerp(1.22, 1, ease.inOutSine(clamp01(q)));
}

/** The rays' opacity at `q` (the mockup's `#prays`). */
export function raysOpacity(q: number): number {
  return 0.85 * clamp01((q - 0.05) / 0.25) * (1 - clamp01((q - 0.7) / 0.2));
}

/** The warm glow ring's opacity at `q` (the mockup's `#pglow`). */
export function glowOpacity(q: number): number {
  return clamp01(q / 0.2) * (1 - clamp01((q - 0.75) / 0.2));
}

/** The title card's entrance and exit at `q` (the mockup's `#ptitle`). */
export function titleCard(q: number): { opacity: number; rise: number; scale: number } {
  const enter = ease.outCubic(clamp01((q - 0.22) / 0.2));
  const leave = clamp01((q - 0.66) / 0.14);
  return { opacity: enter * (1 - leave), rise: (1 - enter) * 16 - leave * 10, scale: 0.96 + 0.04 * enter };
}

/** The veil's x at `t` ms at the reference width: rides in (out-quart), then drifts on linearly. */
export function veilX(t: number): number {
  const p = t / MOCKUP_TRAVEL_MS;
  const enter = ease.outQuart(clamp01(p / 0.42));
  return lerp(-VEIL_W - 40, -1_100, enter) + 150 * clamp01((p - 0.42) / 0.58);
}

/** The old world's zoom at `t` ms: 1 to 1.12, in-out cubic over the mockup's first 0.62. */
export function worldZoom(t: number): number {
  return 1 + 0.12 * ease.inOutCubic(clamp01(t / (0.62 * MOCKUP_TRAVEL_MS)));
}

/** The old sheets' exit at `t` ms: out-cubic over the mockup's first 0.24 (`coverAt`). */
export function sheetsOut(t: number): number {
  return ease.outCubic(clamp01(t / (0.24 * MOCKUP_TRAVEL_MS)));
}
