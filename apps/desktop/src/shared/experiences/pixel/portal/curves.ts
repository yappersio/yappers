// Pixel City's timings (design-system 4.5; the mockup's `PT`, `STATES`,
// `buildPortal`, `paintPortal` and its motion tokens), pure and shared by
// the worker program, the director, the decor and the tests. Raw durations
// are allowed under `portal/**` (plan 6.6).
//
// The block rebuild runs on one clock `t` in fractions of 1100 ms. Each
// 48 px block dithers in over the old UI (`a0`), rebuilds from `s` (13
// states over 0.14, 154 ms) and dithers out from `d0`; the travel card and
// its meter step in and out around them. Phase A ends at `revealAt` (0.63,
// the earliest dither-out) and holds; phase B runs the rest from the
// reveal's own start, so a late arrival delays the dither-out, never the
// blocks' order.

/** The whole transition (`--dur-portal`): its clock unit and its duration. */
export const PORTAL_MS = 1100;
export const PORTAL_DURATION_MS = PORTAL_MS;
/** Dither-in complete everywhere by 0.226 (at most `a0` 0.166 + 0.06): covered by 260 ms. */
export const PORTAL_COVER_AT_MS = 260;
/** The earliest dither-out: `d0 >= 0.63`. */
export const PORTAL_REVEAL = 0.63;
export const PORTAL_REVEAL_AT_MS = Math.round(PORTAL_REVEAL * PORTAL_MS);
/** The mockup's `#portal` still. */
export const PORTAL_STILL = 0.575;

/** The block and its mosaic cell, in CSS px. */
export const BLOCK_PX = 48;
export const MOSAIC_PX = 24;
/** One block's rebuild, as a fraction of the whole (154 ms). */
export const BLOCK_SPAN = 0.14;

/** The 4 x 4 Bayer matrix (ordered dither). */
export const BAYER = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5] as const;

/**
 * A block's states in order: dither-in (`in25` to `in75`), the rebuild
 * (`a1` sharp, `a2` sharp and 50 % mosaic, `a3` mosaic, `a4` bevelled
 * block, `a5` sinking, `a6` sunk with the new block 24 px up, `b1` at 14,
 * `b2` at 6 with sparks, `b3` landed, `b4` bevel, `b5` mosaic, `b6` 50 %
 * mosaic, `b7` sharp), then dither-out (`o75` to `o25`) and `gone`.
 */
export type BlockState =
  | "none"
  | "in25"
  | "in50"
  | "in75"
  | "a1"
  | "a2"
  | "a3"
  | "a4"
  | "a5"
  | "a6"
  | "b1"
  | "b2"
  | "b3"
  | "b4"
  | "b5"
  | "b6"
  | "b7"
  | "o75"
  | "o50"
  | "o25"
  | "gone";

/** The rebuild's states at their offsets within the block's span (the mockup's `STATES`). */
export const REBUILD: ReadonlyArray<readonly [number, BlockState]> = [
  [0, "a1"],
  [0.08, "a2"],
  [0.16, "a3"],
  [0.26, "a4"],
  [0.36, "a5"],
  [0.44, "a6"],
  [0.54, "b1"],
  [0.62, "b2"],
  [0.7, "b3"],
  [0.78, "b4"],
  [0.86, "b5"],
  [0.93, "b6"],
  [1, "b7"],
];

/** One block's clock: its dither-in start, rebuild start and dither-out start (fractions of 1100 ms). */
export interface BlockTiming {
  a0: number;
  s: number;
  d0: number;
}

/** The latest dither-out start: the last block is gone by 1.0 (design-system 4.5). */
export const LAST_DITHER_OUT = 0.94;

/**
 * A block's timing (the mockup's `buildPortal`, with design-system 4.5's
 * cap on `d0` so the last block leaves by 1100 ms): `b` its Bayer threshold
 * (0 to 15/16), `d` its distance from the origin normalised to the farthest
 * corner, `j` its jitter in [0, 1). Since `s` is at most 0.735, the cap
 * never makes a block dither out before it has landed (`s + 0.17`).
 */
export function blockTiming(b: number, d: number, j: number): BlockTiming {
  const a0 = 0.005 + 0.15 * b + 0.02 * j;
  const s = Math.max(0.2 + 0.52 * d + 0.03 * (j - 0.5), a0 + 0.07);
  const d0 = Math.min(LAST_DITHER_OUT, Math.max(s + BLOCK_SPAN + 0.03, 0.63 + 0.27 * d + 0.06 * b));
  return { a0, s, d0 };
}

/** A block's state at `t` (the mockup's `paintPortal` keyframe walk). */
export function blockState(timing: BlockTiming, t: number): BlockState {
  const { a0, s, d0 } = timing;
  if (t < a0) return "none";
  if (t >= d0 + 0.06) return "gone";
  if (t >= d0 + 0.04) return "o25";
  if (t >= d0 + 0.02) return "o50";
  if (t >= d0) return "o75";
  if (t >= s) {
    let state: BlockState = "a1";
    for (const [offset, name] of REBUILD) {
      if (t >= s + offset * BLOCK_SPAN) state = name;
      else break;
    }
    return state;
  }
  if (t >= a0 + 0.06) return "a1";
  if (t >= a0 + 0.04) return "in75";
  if (t >= a0 + 0.02) return "in50";
  return "in25";
}

/** When a block reaches `b2` (its sparks' start), as a fraction. */
export function sparkStart(timing: BlockTiming): number {
  return timing.s + 0.62 * BLOCK_SPAN;
}

/** A spark's flight (the mockup's `.spark`, 420 ms in 4 steps). */
export const SPARK_MS = 420;
export const SPARK_STEPS = 4;
/** The sparks' fixed pool (design-system 4.5). */
export const SPARK_POOL = 24;

/** The travel card's dither steps (the mockup's `d25`...`d75`), as [from, to, mask] in fractions. */
export const CARD_IN: ReadonlyArray<readonly [number, number, 25 | 50 | 75]> = [
  [0.3, 0.33, 25],
  [0.33, 0.36, 50],
  [0.36, 0.39, 75],
];
export const CARD_OUT: ReadonlyArray<readonly [number, number, 25 | 50 | 75]> = [
  [0.81, 0.84, 75],
  [0.84, 0.87, 50],
  [0.87, 0.9, 25],
];
/** The card shows fully between these. */
export const CARD_FULL = [0.39, 0.81] as const;

/** The meter's 16 segments fill over 0.3 to 0.8: segment `k` fills when `round((t - .3) / .5 * 16) > k`. */
export const METER_SEGMENTS = 16;
export function meterFillAt(k: number): number {
  return 0.3 + ((k + 0.5) / METER_SEGMENTS) * 0.5;
}

// ---------------------------------------------------------------------------
// The quick portal (480 ms): dither-in 0 to 100 in four steps (covered at
// 110), a stepped mosaic crossfade to the destination's mosaic 100 to 300,
// then phase B from 300: the mosaic re-resolves and the blocks dither out by
// their distance from the origin.

export const QUICK_MS = 480;
export const QUICK_COVER_AT_MS = 110;
export const QUICK_REVEAL_AT_MS = 300;

// ---------------------------------------------------------------------------
// The shell's stepped loops (the mockup's keyframes).

/** A keyframe list that holds each value until the next offset (`steps(1, jump-end)` per segment). */
export function heldKeys<K extends Record<string, string | number>>(keys: ReadonlyArray<readonly [number, K]>): Keyframe[] {
  return keys.map(([offset, values]) => ({ offset, easing: "steps(1, jump-end)", ...values }));
}

/** `.blink` (1600 ms) and `.twk` (3000 ms): lit 70 %, dim to .15 for the rest. */
export const BLINK_MS = 1600;
export const TWINKLE_MS = 3000;
/** The status sign's last bar (2600 ms). */
export const NET_BLINK_MS = 2600;
export const BLINK_KEYS = heldKeys([
  [0, { opacity: 1 }],
  [0.71, { opacity: 0.15 }],
  [1, { opacity: 0.15 }],
]);

/** The beacon's shimmer (1600 ms): the dither pattern moves one unit at half time. */
export const SHIMMER_MS = 1600;
export const SHIMMER_DELAYS = [-1060, -530, 0] as const;

/** The beacon rises in 6 steps over 360 ms and sinks in 4 over 240 ms. */
export const RISE_MS = 360;
export const RISE_STEPS = 6;
export const SINK_MS = 240;
export const SINK_STEPS = 4;

/** The live equaliser (`eq`, 900 ms in 3 steps; the voice tile's is 700 ms). */
export const EQ_MS = 900;
export const EQ_DELAYS = [-300, 0, -600] as const;
export const EQ_KEYS: Keyframe[] = [
  { offset: 0, transform: "scaleY(0.5)" },
  { offset: 0.5, transform: "scaleY(1)" },
  { offset: 1, transform: "scaleY(0.25)" },
];

/** The festoon bulbs (`twinkle`, 2400 ms): lit 60 %, dim 20 %, lit again. */
export const BULB_MS = 2400;
export const BULB_KEYS = heldKeys([
  [0, { opacity: 1 }],
  [0.61, { opacity: 0.35 }],
  [0.81, { opacity: 1 }],
  [1, { opacity: 1 }],
]);

/** The typing dots and the stepped hover lift use `--steps-pixel`; the entrance's dither-in is 280 ms in 4 steps. */
export const ARRIVAL_MS = 280;
export const FLASH_MS = 1400;

/** The speaking ring's breath (1400 ms): full, a 4 % swell at .7, gone. */
export const BREATHE_MS = 1400;
export const BREATHE_KEYS = heldKeys([
  [0, { opacity: 1, transform: "scale(1)" }],
  [0.31, { opacity: 0.7, transform: "scale(1.04)" }],
  [0.61, { opacity: 0, transform: "scale(1)" }],
  [1, { opacity: 0, transform: "scale(1)" }],
]);
