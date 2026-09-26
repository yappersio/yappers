// Horizon's motion curves (design-system 4.4 "Portal"; the mockup's motion
// tokens and `applyPortal(ctx, p)`). The portal is one progress p over 1150 ms
// from which every layer's pose is derived: the globe roll (in-out cubic over
// the first 84 %), the seam sweeping across the window (in-out sine), the
// panels sinking in a wave as the seam reaches them and springing back after
// it passes (a damped cosine), the beacons sliding along the arc with a small
// overshoot, and the title card. These are pure functions of p; the director
// samples them into keyframes. Raw durations are allowed here (plan 6.6).

import { clamp01, lerp } from "../geometry";

// ---------------------------------------------------------------------------
// Tokens.

/** `--spring-lift` (500, 32): hover lifts and presses. */
const SPRING_LIFT =
  "linear(0, 0.047, 0.156, 0.295, 0.446, 0.585, 0.706, 0.807, 0.888, 0.947, 0.988, 1.015, " +
  "1.031, 1.038, 1.039, 1.036, 1.032, 1.026, 1.02, 1.015, 1.01, 1.007, 1.004, 1.002, 1, 0.999, " +
  "0.999, 0.999, 1)";
/** `--ease-out`. */
export const EASE_OUT = "cubic-bezier(0.22, 1, 0.36, 1)";

/** The focused beacon's orbit turns once in 26 s. */
export const ORBIT_MS = 26_000;
/** A beacon's sonar ring (`.sonar.go`). */
const SONAR_MS = 1_600;
/** The delivered tick's pop (`.tick.pop`). */
const TICK_POP_MS = 420;
/** A message's arrival: the light's sweep and the fresh tint's fade. */
const SWEEP_MS = 1_100;
const SWEEP_DELAY_MS = 120;
const FRESH_MS = 1_800;

/** One sonar ring leaving a beacon (scale 1 to 2.4, fading out). */
export function sonarAnimation(ring: Element): Animation {
  return ring.animate(
    [
      { transform: "scale(1)", opacity: 0.9 },
      { transform: "scale(2.4)", opacity: 0 },
    ],
    { duration: SONAR_MS, easing: EASE_OUT },
  );
}

// ---------------------------------------------------------------------------
// Easing.

export const easeInOutCubic = (t: number): number =>
  t < 0.5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2;
export const easeInOutSine = (t: number): number => -(Math.cos(Math.PI * t) - 1) / 2;

/** Smoothstep of `v` between `a` and `b`. */
export function smooth(a: number, b: number, v: number): number {
  const t = clamp01((v - a) / (b - a));
  return t * t * (3 - 2 * t);
}

// ---------------------------------------------------------------------------
// The portal's timing.

export interface PortalTiming {
  duration: number;
  coverAt: number;
  revealAt: number;
}

/**
 * The full portal: the mockup's 1150 ms. The old content of the stage is gone
 * by 0.396 (its fade ends 0.03 before the seam reaches the stage's centre from
 * either side), so the route changes there and phase B starts at once; the
 * side panel the seam reaches last keeps its old content in a still copy
 * until the seam passes it.
 */
export const HORIZON_PORTAL: PortalTiming = { duration: 1_150, coverAt: 455, revealAt: 455 };
/** The quick portal (design-system 4.4): the seam and beacons only, content out and in. */
export const HORIZON_QUICK: PortalTiming = { duration: 480, coverAt: 140, revealAt: 280 };

/** The roll and seam complete at this fraction of the portal. */
export const ROLL_END = 0.84;
/** The world's roll at mid-transition (`--world-roll`), in degrees. */
const ROLL_DEG = 11;
/** The seam starts and ends this far outside the window. */
const SEAM_OVERSHOOT = 280;

/** The roll's own progress: 0 to 1 over the first 84 %. */
export function rollProgress(p: number): number {
  return clamp01(p / ROLL_END);
}

/**
 * The two worlds' roll (degrees) at p for a travel toward `dir` (1: the
 * destination stands to the right on the arc): the old world rolls away from
 * 0 to -22 dir, the new one rolls in from 22 dir to 0.
 */
export function worldRoll(p: number, dir: 1 | -1): { out: number; in: number } {
  const e = easeInOutCubic(rollProgress(p));
  return { out: -dir * 2 * ROLL_DEG * e, in: dir * 2 * ROLL_DEG * (1 - e) };
}

/** The roll's velocity, 0 to 1 (the ghosts' strength). */
export function rollVelocity(p: number): number {
  const pr = rollProgress(p);
  if (pr >= 1) return 0;
  return (pr < 0.5 ? 12 * pr * pr : 12 * (1 - pr) ** 2) / 3;
}

/** The seam's x on a window `width` wide. */
export function seamX(p: number, dir: 1 | -1, width: number): number {
  const s = easeInOutSine(rollProgress(p));
  return dir > 0
    ? lerp(width + SEAM_OVERSHOOT, -SEAM_OVERSHOOT, s)
    : lerp(-SEAM_OVERSHOOT, width + SEAM_OVERSHOOT, s);
}

/** The seam leans with the globe's curvature, up to 5 degrees at the window's edges. */
export function seamTilt(x: number, dir: 1 | -1, width: number): number {
  return ((x - width / 2) / (width / 2)) * 5 * dir;
}

/** The seam group's opacity: in over the first 8 %, out over the last 10 % of the roll. */
export function seamOpacity(p: number): number {
  const pr = rollProgress(p);
  return smooth(0, 0.08, pr) * (1 - smooth(0.9, 1, pr));
}

/** The moment the seam reaches a panel centred at `cx` (the mockup's `p.t`). */
export function seamReaches(cx: number, dir: 1 | -1, width: number): number {
  const span = width + 2 * SEAM_OVERSHOOT;
  const u = dir > 0 ? (width + SEAM_OVERSHOOT - cx) / span : (cx + SEAM_OVERSHOOT) / span;
  return (ROLL_END * Math.acos(1 - 2 * clamp01(u))) / Math.PI;
}

/**
 * A panel's depth at p (the mockup's `wave`): it sinks as the seam nears
 * (the 0.2 before `t`), stays down for `hold`, then springs back with a
 * damped cosine (about 3 % past rest) over 0.36.
 */
export function wave(p: number, t: number, hold = 0): number {
  const a = 0.2;
  const b = 0.36;
  if (p <= t - a) return 0;
  if (p < t) return easeInOutSine((p - (t - a)) / a);
  if (p < t + hold) return 1;
  const u = (p - t - hold) / b;
  if (u >= 1) return 0;
  return Math.exp(-3.6 * u) * Math.cos(7.4 * u) * (1 - u);
}

/** A sunk panel's pose: `perspective(1600px) translateY(22r) rotateX(8r) scale(1 - .07r)`. */
export function panelTransform(r: number): string {
  const f = (value: number, digits: number) =>
    (Math.round(value * 10 ** digits) / 10 ** digits).toString();
  return (
    `perspective(1600px) translate3d(0px, ${f(22 * r, 2)}px, 0px) ` +
    `rotateX(${f(8 * r, 3)}deg) scale(${f(1 - 0.07 * r, 4)})`
  );
}

/** How each glass surface clears at the bottom of its dip (`clear`), and the blur it keeps. */
export const PANEL_GLASS = {
  ornament: { hold: 0, clear: 0.35, blurMin: 12 },
  nav: { hold: 0, clear: 0.55, blurMin: 8 },
  stage: { hold: 0.18, clear: 0.86, blurMin: 0.5 },
  context: { hold: 0, clear: 0.55, blurMin: 8 },
} as const;

/** The frost that shows at depth `r` (the blur falling from 30 px to `blurMin`, as opacity). */
export function frostAt(r: number, blurMin: number): number {
  const depth = Math.max(0, r) ** 0.7;
  return 1 - depth * (1 - blurMin / 30);
}

/** The tint that shows at depth `r` (`--clear`). */
export function tintAt(r: number, clear: number): number {
  return 1 - clear * Math.max(0, r);
}

/** The old content of a panel the seam reaches at `t` fades out before it. */
export function contentOut(p: number, t: number): number {
  return 1 - smooth(t - 0.13, t - 0.03, p);
}

/** The new content fades in as the panel springs back. */
export function contentIn(p: number, t: number, hold = 0): number {
  const at = t + hold;
  return smooth(at + 0.01, at + 0.13, p);
}

/** The beacons' progress to the new focus: in-out cubic from 4 %, overshooting 3.5 % at the end. */
export function ringProgress(p: number): number {
  const overshoot = 0.035 * Math.sin(Math.PI * clamp01((p - 0.62) / 0.38));
  return easeInOutCubic(clamp01((p - 0.04) / 0.8)) + overshoot;
}

/** The title card: in over 0.30 to 0.39, out over 0.57 to 0.64, rising 10 px then leaving 8 px up. */
export function titleCard(p: number): { opacity: number; y: number; tracking: number } {
  return {
    opacity: smooth(0.3, 0.39, p) * (1 - smooth(0.57, 0.64, p)),
    y: 10 * (1 - smooth(0.3, 0.42, p)) - 8 * smooth(0.57, 0.64, p),
    // The tracking closing from 0.44em to 0.30em, as a horizontal scale of the name.
    tracking: 1 + (0.14 / 1.3) * (1 - smooth(0.3, 0.46, p)),
  };
}

// ---------------------------------------------------------------------------
// The small decor's one-shots and functional loops (transform and opacity).

/** `--dur-*` of the speaking ring (`speak`, 3.4 s) and the list's breath (`breathe-sm`, 1.9 s). */
const SPEAK_MS = 3_400;
const BREATHE_MS = 1_900;
const EASE_IN_OUT = "ease-in-out";

const scale = (value: number) => `scale(${value})`;

/**
 * A speaking ring's animations: on the voice stage the ring's own beat
 * (`speak`), its glow (`speak-glow`) and the widening halo (`speak-halo`); in
 * a list the glow's breath (`breathe-sm`). Phase-locked to the document
 * timeline, so every ring of one person beats in step.
 */
export function speakAnimations(ring: Element, stage: boolean): Animation[] {
  const glow = ring.querySelector('[data-part="glow"]');
  const halo = ring.querySelector('[data-part="halo"]');
  const animations: Animation[] = [];
  const period = stage ? SPEAK_MS : BREATHE_MS;
  if (stage) {
    const beats: Array<[number, number]> = [
      [0, 1], [0.08, 1.045], [0.16, 1.015], [0.24, 1.06], [0.34, 1.02], [0.44, 1.05],
      [0.56, 1.01], [0.66, 1.04], [0.76, 1], [0.88, 1.03], [1, 1],
    ];
    animations.push(
      ring.animate(beats.map(([offset, value]) => ({ offset, transform: scale(value) })), {
        duration: SPEAK_MS,
        iterations: Infinity,
        easing: EASE_IN_OUT,
      }),
    );
    if (glow !== null) {
      const glowKeys: Array<[number, number, number]> = [
        [0, 0.55, 0.94], [0.08, 0.95, 1.02], [0.24, 1, 1.04], [0.56, 0.6, 0.97],
        [0.66, 0.9, 1.01], [0.76, 0.45, 0.94], [1, 0.55, 0.94],
      ];
      animations.push(
        glow.animate(
          glowKeys.map(([offset, opacity, value]) => ({ offset, opacity, transform: scale(value) })),
          { duration: SPEAK_MS, iterations: Infinity, easing: EASE_IN_OUT },
        ),
      );
    }
    if (halo !== null) {
      animations.push(
        halo.animate(
          [
            { offset: 0, transform: scale(1), opacity: 0.8 },
            { offset: 0.6, transform: scale(1.32), opacity: 0 },
            { offset: 1, transform: scale(1.32), opacity: 0 },
          ],
          { duration: SPEAK_MS, iterations: Infinity, easing: "ease-out" },
        ),
      );
    }
  } else if (glow !== null) {
    animations.push(
      glow.animate(
        [
          { offset: 0, opacity: 0.35, transform: scale(0.9) },
          { offset: 0.5, opacity: 1, transform: scale(1.08) },
          { offset: 1, opacity: 0.35, transform: scale(0.9) },
        ],
        { duration: BREATHE_MS, iterations: Infinity, easing: EASE_IN_OUT },
      ),
    );
  }
  const now = document.timeline.currentTime;
  if (typeof now === "number") {
    for (const animation of animations) animation.startTime = Math.floor(now / period) * period;
  }
  return animations;
}

/** The delivered tick: the first stroke slides 2 units back, the second appears, the glyph pops. */
export function tickAnimations(glyph: HTMLElement): Animation[] {
  const first = glyph.querySelector('[data-part="first"]');
  const second = glyph.querySelector('[data-part="second"]');
  const animations = [
    glyph.animate(
      [{ transform: scale(1) }, { offset: 0.4, transform: scale(1.35) }, { transform: scale(1) }],
      { duration: TICK_POP_MS, easing: SPRING_LIFT },
    ),
  ];
  if (first !== null) {
    animations.push(
      first.animate([{ transform: "translateX(0px)" }, { transform: "translateX(-1.33px)" }], {
        duration: TICK_POP_MS,
        easing: SPRING_LIFT,
      }),
    );
  }
  if (second !== null) {
    animations.push(
      second.animate([{ opacity: 0 }, { opacity: 1 }], {
        duration: 380,
        delay: 90,
        easing: EASE_OUT,
        fill: "backwards",
      }),
    );
  }
  return animations;
}

/**
 * An arriving group's one-shots: the fresh tint fading out over 1.8 s, and
 * the light's sweep crossing it (a 250 %-wide gradient moving from -72 % to
 * 24 % of its width, the mockup's `background-position` 120 % to -40 %).
 */
export function arrivalAnimations(tint: Element, sweep: Element): Animation[] {
  return [
    tint.animate([{ opacity: 1 }, { opacity: 0 }], {
      duration: FRESH_MS,
      easing: EASE_OUT,
      fill: "both",
    }),
    sweep.animate(
      [
        { transform: "translateX(-72%)", opacity: 1 },
        { transform: "translateX(24%)", opacity: 0 },
      ],
      { duration: SWEEP_MS, delay: SWEEP_DELAY_MS, easing: EASE_OUT, fill: "both" },
    ),
  ];
}
