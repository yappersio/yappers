// Relay's timing and curves (design-system 4.6; the mockup's motion tokens
// and keyframes, ported literally). Every raw duration and easing of the
// pack lives here (plan 6.6 allows them under `portal/**`): the relay jump's
// timeline table with its phases, the band position `bx`, the quick
// variant, and the ambient and live loops the decor plays through WAAPI
// (the sweep line, the door glitch, link-map packets, the door marker).

/** The mockup's easings. */
export const EASE = {
  /** `--ease-out`. */
  out: "cubic-bezier(.16, 1, .3, 1)",
  /** `--ease-in-out`. */
  inOut: "cubic-bezier(.65, 0, .35, 1)",
  /** `--ease-snap`: hard wipes and the door marker. */
  snap: "cubic-bezier(.9, 0, .1, 1)",
  /** The place bursting out of its card. */
  depart: "cubic-bezier(.7, 0, .2, 1)",
  /** The arriving place collapsing into its card. */
  collapse: "cubic-bezier(.75, 0, .2, 1)",
  /** The band's three segments. */
  bandIn: "cubic-bezier(.18, .72, .3, 1)",
  bandOut: "cubic-bezier(.55, 0, .85, .35)",
  /** The arriving place settling. */
  settle: "cubic-bezier(.2, .8, .4, 1)",
  /** The progress fill and the route packet. */
  fill: "cubic-bezier(.3, .62, .5, 1)",
  /** The lime slashes. */
  slash: "cubic-bezier(.3, 0, .7, 1)",
  /** The quick variant's one band easing. */
  quick: "cubic-bezier(.55, 0, .35, 1)",
} as const;

// ---------------------------------------------------------------------------
// The relay jump (1150 ms = depart 150 + relay 680 + arrive 320).

export const JUMP_MS = 1_150;
export const JUMP_COVER_AT = 150;
export const JUMP_REVEAL_AT = 830;

/** The covered area at the reference window 1440 x 900 (lengths scale from it). */
export const WC_REF = 1_344;
export const HC_REF = 860;

/** The band's geometry at the reference: width, the lag of the colour window, the slant. */
export const BAND_W = 150;
export const BAND_LAG = 120;
export const BAND_SLANT = 200;
/** `atan(200 / 860)`: the band's skew, degrees. */
export const BAND_SKEW_DEG = -13.09;

/**
 * The band position `bx` as fractions of `Wc` at fractions of the jump (the
 * mockup's `pt-bx`: 1400, 700, 540 and -620 px at the reference), with the
 * easing of the segment each keyframe starts.
 */
export const BAND_KEYS: ReadonlyArray<{ at: number; bx: number; easing: string }> = [
  { at: 0.13, bx: 1_400 / WC_REF, easing: EASE.bandIn },
  { at: 0.38, bx: 700 / WC_REF, easing: "linear" },
  { at: 0.47, bx: 540 / WC_REF, easing: EASE.bandOut },
  { at: 830 / JUMP_MS, bx: -620 / WC_REF, easing: "linear" },
];

/** The departing place drifts this far left while the band pushes it out (reference px). */
export const DEPART_DRIFT = -380;

/** The arriving place's zoom keys (`pt-zoom`, origin 0 0, at the reference). */
export const ZOOM_KEYS: ReadonlyArray<{ at: number; x: number; y: number; scale: number; easing: string }> = [
  { at: 0.13, x: 366.24, y: -34.4, scale: 1.08, easing: "linear" },
  { at: 0.417, x: 142, y: -17.9, scale: 1.0417, easing: EASE.settle },
  { at: 0.52, x: -18.8, y: -12, scale: 1.028, easing: "linear" },
  { at: 830 / JUMP_MS, x: 0, y: 0, scale: 1, easing: "linear" },
];

/** A row of the timeline table (design-system 4.6): phase, layer and its window in ms. */
export interface TimelineRow {
  phase: "A" | "B";
  layer: string;
  start: number;
  end: number;
}

/** The relay jump's table; `curves.test.ts` checks the phases against it. */
export const JUMP_TIMELINE: readonly TimelineRow[] = [
  { phase: "A", layer: "scrim in", start: 0, end: 35 },
  { phase: "A", layer: "depart burst", start: 0, end: 150 },
  { phase: "A", layer: "depart colour flicker", start: 0, end: 150 },
  { phase: "A", layer: "glitch slices", start: 0, end: 598 },
  { phase: "A", layer: "band group", start: 150, end: 830 },
  { phase: "A", layer: "departing window", start: 150, end: 830 },
  { phase: "A", layer: "destination lime window", start: 150, end: 830 },
  { phase: "A", layer: "destination colour window", start: 150, end: 830 },
  { phase: "A", layer: "hud in", start: 92, end: 121 },
  { phase: "A", layer: "log lines", start: 150, end: 520 },
  { phase: "A", layer: "route packet and fill", start: 150, end: 830 },
  { phase: "A", layer: "blocks", start: 20, end: 764 },
  { phase: "A", layer: "slashes", start: 150, end: 780 },
  { phase: "A", layer: "scanlines and grain", start: 0, end: 830 },
  { phase: "B", layer: "hud out", start: 830, end: 899 },
  { phase: "B", layer: "arrive collapse", start: 830, end: 1_081 },
  { phase: "B", layer: "scrim out", start: 860, end: 1_058 },
  { phase: "B", layer: "colour out", start: 1_081, end: 1_150 },
  { phase: "B", layer: "regions", start: 850, end: 1_150 },
];

/** The last end of each phase in a timeline table. */
export function phaseEnds(rows: readonly TimelineRow[]): { a: number; b: number } {
  return rows.reduce(
    (ends, row) => (row.phase === "A" ? { ...ends, a: Math.max(ends.a, row.end) } : { ...ends, b: Math.max(ends.b, row.end) }),
    { a: 0, b: 0 },
  );
}

/** The HUD log lines' reveal: 14 steps of 130 ms from these starts (the mockup's `--d`). */
export const LOG_STARTS = [150, 230, 310, 390] as const;
export const LOG_MS = 130;
export const LOG_STEPS = 14;

/** The four flicker blocks (the mockup's `pt-blk`): box at the reference, colour role, delay. */
export const BLOCKS: ReadonlyArray<{ x: number; y: number; w: number; h: number; tone: "lime" | "orange" | "paper"; delay: number }> = [
  { x: 180, y: 212, w: 132, h: 10, tone: "lime", delay: 40 },
  { x: 420, y: 588, w: 64, h: 18, tone: "orange", delay: 90 },
  { x: 760, y: 338, w: 210, h: 6, tone: "paper", delay: 20 },
  { x: 96, y: 470, w: 40, h: 40, tone: "lime", delay: 120 },
];

/** Opacity keys of a block over the jump (`pt-blk`, as fractions of 1150 ms). */
export const BLOCK_KEYS: ReadonlyArray<{ at: number; opacity: number }> = [
  { at: 0, opacity: 0 },
  { at: 0.2, opacity: 1 },
  { at: 0.22, opacity: 0 },
  { at: 0.34, opacity: 1 },
  { at: 0.36, opacity: 0 },
  { at: 0.4, opacity: 1 },
  { at: 0.56, opacity: 0 },
];

/** The five slashes (`pt-slash`): row, length, thickness and delay at the reference. */
export const SLASHES: ReadonlyArray<{ y: number; w: number; h: number; delay: number }> = [
  { y: 150, w: 180, h: 5, delay: 150 },
  { y: 402, w: 320, h: 3, delay: 230 },
  { y: 512, w: 90, h: 9, delay: 300 },
  { y: 690, w: 240, h: 4, delay: 360 },
  { y: 268, w: 130, h: 3, delay: 420 },
];
export const SLASH_MS = 360;
export const SLASH_FROM = 1_500;
export const SLASH_TO = -420;

/** The departing place's glitch slices: band `t`/`h` in % of the height, offsets a, b, c in px, inverted or not. */
export const SOURCE_SLICES: ReadonlyArray<{ t: number; h: number; a: number; b: number; c: number; invert: boolean }> = [
  { t: 7, h: 5, a: -46, b: 84, c: -18, invert: false },
  { t: 19, h: 3, a: 28, b: -120, c: 40, invert: true },
  { t: 33, h: 9, a: -22, b: 48, c: -58, invert: false },
  { t: 51, h: 2.5, a: 60, b: -150, c: 22, invert: true },
  { t: 63, h: 7, a: -36, b: 96, c: -14, invert: false },
  { t: 84, h: 4, a: 18, b: -70, c: 30, invert: false },
];

/** The destination duotone's three slices. */
export const DESTINATION_SLICES: ReadonlyArray<{ t: number; h: number; a: number; b: number; c: number; invert: boolean }> = [
  { t: 12, h: 4, a: 30, b: -26, c: 48, invert: false },
  { t: 46, h: 6, a: -40, b: 24, c: -20, invert: false },
  { t: 77, h: 3, a: 22, b: -52, c: 16, invert: false },
];

/** `pt-slice`: which offset holds from each fraction of the jump (steps). */
export const SLICE_KEYS: ReadonlyArray<{ at: number; offset: "0" | "a" | "b" | "c" }> = [
  { at: 0, offset: "0" },
  { at: 0.06, offset: "a" },
  { at: 0.1, offset: "b" },
  { at: 0.14, offset: "0" },
  { at: 0.24, offset: "c" },
  { at: 0.28, offset: "0" },
  { at: 0.34, offset: "a" },
  { at: 0.39, offset: "b" },
  { at: 0.46, offset: "c" },
  { at: 0.52, offset: "0" },
];

// ---------------------------------------------------------------------------
// The quick variant (duration 420): A hard-cuts to orange 0 to 60 (coverAt
// 60), the band sweeps from 40 with one easing and holds at 300; B (revealAt
// 300) completes the band 300 to 360 and fades the colour window and reveals
// the regions 300 to 420.

export const QUICK_MS = 420;
export const QUICK_COVER_AT = 60;
export const QUICK_REVEAL_AT = 300;
/**
 * The band's quick path, as fractions of `Wc`: from, the hold at revealAt
 * (the colour window then covers the whole area), the end; the sweep starts
 * at `start` and phase B completes it in `finish` ms.
 */
export const QUICK_BAND = { from: 1_400 / WC_REF, hold: -0.4, to: -620 / WC_REF, start: 40, finish: 60 } as const;

// ---------------------------------------------------------------------------
// Ambient and live loops of the decor (design-system 4.6, 5.4).

/** The status line's pip (`pip`): opacity 1 to .45 and back over 2.4 s. */
export const PIP_MS = 2_400;
export const PIP_KEYS: ReadonlyArray<{ at: number; opacity: number }> = [
  { at: 0, opacity: 1 },
  { at: 0.5, opacity: 0.45 },
  { at: 1, opacity: 1 },
];
/** The place card's sweep line: once every 7 s, crossing in the last 28 %. */
export const SWEEP_MS = 7_000;
/** The inactive doors' glitch: once every 7 s, phase-shifted per Space. */
export const DOOR_GLITCH_MS = 7_000;
/** The door marker's slide. */
export const MARKER_MS = 360;
/** The target door's header flicker while a jump runs (`door-flick`, 16 % of the jump). */
export const DOOR_FLICKER_MS = 184;
/** Packets along connected voice links: direct and relayed. */
export const PACKET_MS = 1_400;
export const RELAY_PACKET_MS = 2_400;
/** The colour layer scanning into the Space peek's art when it opens. */
export const PEEK_SCAN_MS = 240;
/** The arriving message group's lime scan line (`msg-scan`, 60 ms late). */
export const ARRIVAL_SCAN_MS = 620;
export const ARRIVAL_SCAN_DELAY = 60;
/** `breathe`: the speaking ring's scale and opacity over 1.6 s; the outer ring 0.4 s behind. */
export const BREATHE_MS = 1_600;
export const BREATHE_OUTER_LAG = 400;
export const BREATHE_KEYS: ReadonlyArray<{ at: number; scale: number; opacity: number; easing: string }> = [
  { at: 0, scale: 1, opacity: 1, easing: "ease-in-out" },
  { at: 0.5, scale: 1.055, opacity: 0.6, easing: "ease-in-out" },
  { at: 1, scale: 1, opacity: 1, easing: "linear" },
];
/** `msg-scan`: the arrival line's width and opacity. */
export const ARRIVAL_SCAN_KEYS: ReadonlyArray<{ at: number; scale: number; opacity: number }> = [
  { at: 0, scale: 0, opacity: 1 },
  { at: 0.7, scale: 1, opacity: 1 },
  { at: 1, scale: 1, opacity: 0 },
];
/** The peer accent: the scan line under the landing clone, then the snap (steps). */
export const PEER_LAND_AT = 300;
export const PEER_SCAN_MS = 140;
export const PEER_SNAP_MS = 80;
export const PEER_SNAP_KEYS: ReadonlyArray<{ at: number; transform: string }> = [
  { at: 0, transform: "translateX(-3px)" },
  { at: 0.5, transform: "translateX(2px)" },
  { at: 1, transform: "none" },
];
/** The switch accent's band sweep, inside the 560 ms budget of design-system 2.10. */
export const SWITCH_ACCENT_MS = 560;

/** `door-signal`: the glitch pose at fractions of its 7 s cycle (steps). */
export const DOOR_GLITCH_KEYS: ReadonlyArray<{ at: number; transform: string }> = [
  { at: 0, transform: "none" },
  { at: 0.95, transform: "translateX(-4px)" },
  { at: 0.956, transform: "translateX(3px) scaleY(1.04)" },
  { at: 0.962, transform: "none" },
];

/** `place-sweep`: the line's offset (px) and opacity at fractions of its 7 s cycle. */
export const SWEEP_KEYS: ReadonlyArray<{ at: number; y: number; opacity: number }> = [
  { at: 0, y: 0, opacity: 0 },
  { at: 0.72, y: 0, opacity: 0 },
  { at: 0.73, y: 0.0625, opacity: 0.55 },
  { at: 1, y: 1, opacity: 0.15 },
];

// ---------------------------------------------------------------------------
// Curve helpers.

/** A cubic Bezier easing as a function of progress (the CSS definition, solved by bisection). */
export function cubicBezier(x1: number, y1: number, x2: number, y2: number): (t: number) => number {
  const axis = (a: number, b: number, s: number) => 3 * a * s * (1 - s) ** 2 + 3 * b * s ** 2 * (1 - s) + s ** 3;
  return (t) => {
    if (t <= 0) return 0;
    if (t >= 1) return 1;
    let low = 0;
    let high = 1;
    for (let step = 0; step < 40; step += 1) {
      const mid = (low + high) / 2;
      if (axis(x1, x2, mid) < t) low = mid;
      else high = mid;
    }
    return axis(y1, y2, (low + high) / 2);
  };
}

/** The easing function of one of the easings above (`linear` or a `cubic-bezier`). */
export function easingFunction(easing: string): (t: number) => number {
  const match = /^cubic-bezier\(([^)]+)\)$/.exec(easing.trim());
  if (match === null) return (t) => Math.max(0, Math.min(1, t));
  const [x1, y1, x2, y2] = match[1].split(",").map((part) => Number.parseFloat(part));
  return cubicBezier(x1, y1, x2, y2);
}

/** The band position `bx` (fraction of `Wc`) at progress `p` of the jump, as the WAAPI keyframes play it. */
export function bandAt(p: number): number {
  const first = BAND_KEYS[0];
  if (p <= first.at) return first.bx;
  for (let index = 1; index < BAND_KEYS.length; index += 1) {
    const from = BAND_KEYS[index - 1];
    const to = BAND_KEYS[index];
    if (p <= to.at) {
      const local = (p - from.at) / (to.at - from.at);
      return from.bx + (to.bx - from.bx) * easingFunction(from.easing)(local);
    }
  }
  return BAND_KEYS[BAND_KEYS.length - 1].bx;
}
