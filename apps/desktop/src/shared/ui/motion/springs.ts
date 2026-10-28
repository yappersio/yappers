// Spring curves (design-system 3.7): each experience has a standard spring
// and a soft one, given as stiffness, damping and mass. The same configs
// drive `motion/react` (`{ type: "spring", ... }`) and, sampled at 25
// points over the spring's duration, the CSS `linear()` easings of the
// `--hub-ease-spring` and `--hub-ease-spring-soft` tokens, so a CSS
// transition, a WAAPI keyframe list and a `motion` spring settle alike.
// Raw animation durations and easings are allowed in this module (plan 6.6).

import type { ExperienceId } from "../../theme/experiences";
import type { SpringConfig } from "../../theme/themePack";

export interface SpringCurve {
  config: SpringConfig;
  /** How long the curve runs; the token `--hub-motion-spring` (or `-soft`). */
  durationMs: number;
  /** The CSS easing, `linear(...)` with `SPRING_POINTS` stops. */
  linear: string;
}

/** Stops of each `linear()` easing (design-system 3.7). */
export const SPRING_POINTS = 25;

/**
 * The spring's displacement toward 1 at `seconds`, starting at rest at 0:
 * the damped harmonic oscillator in its under, critical and over damped
 * forms.
 */
export function springAt(config: SpringConfig, seconds: number): number {
  if (seconds <= 0) return 0;
  const omega = Math.sqrt(config.stiffness / config.mass);
  const zeta = config.damping / (2 * Math.sqrt(config.stiffness * config.mass));
  if (zeta < 1) {
    const damped = omega * Math.sqrt(1 - zeta * zeta);
    const envelope = Math.exp(-zeta * omega * seconds);
    return (
      1 -
      envelope * (Math.cos(damped * seconds) + ((zeta * omega) / damped) * Math.sin(damped * seconds))
    );
  }
  if (zeta === 1) return 1 - Math.exp(-omega * seconds) * (1 + omega * seconds);
  const root = Math.sqrt(zeta * zeta - 1);
  const r1 = -omega * (zeta - root);
  const r2 = -omega * (zeta + root);
  return 1 - (r2 * Math.exp(r1 * seconds) - r1 * Math.exp(r2 * seconds)) / (r2 - r1);
}

/** The spring as a progress curve over `durationMs`: `t` in [0, 1], ending exactly at 1. */
export function springCurve(config: SpringConfig, durationMs: number): (t: number) => number {
  return (t) => (t >= 1 ? 1 : springAt(config, (t * durationMs) / 1_000));
}

function round3(value: number): number {
  return Math.round(value * 1_000) / 1_000;
}

/** The `linear()` easing of a spring, sampled at `points` evenly spaced stops. */
export function springLinear(config: SpringConfig, durationMs: number, points = SPRING_POINTS): string {
  const curve = springCurve(config, durationMs);
  const stops: number[] = [];
  for (let index = 0; index < points; index += 1) {
    stops.push(round3(curve(index / (points - 1))));
  }
  return `linear(${stops.join(", ")})`;
}

function spring(stiffness: number, damping: number, durationMs: number, mass = 1): SpringCurve {
  const config = { stiffness, damping, mass };
  return { config, durationMs, linear: springLinear(config, durationMs) };
}

/** Springs S1 to S12 of design-system 3.7: `spring` is the standard one, `soft` the soft one. */
export const EXPERIENCE_SPRINGS: Record<ExperienceId, { spring: SpringCurve; soft: SpringCurve }> = {
  sky: { spring: spring(380, 24, 560), soft: spring(260, 28, 510) },
  night: { spring: spring(520, 24, 590), soft: spring(380, 36, 380) },
  lens: { spring: spring(380, 30, 450), soft: spring(300, 30, 480) },
  horizon: { spring: spring(500, 32, 410), soft: spring(320, 26, 480) },
  pixel: { spring: spring(700, 30, 380, 0.8), soft: spring(420, 36, 400) },
  relay: { spring: spring(520, 40, 370), soft: spring(300, 32, 420) },
  terminal: { spring: spring(380, 30, 450), soft: spring(300, 30, 480) },
};

/** A spring for `motion/react`. */
export function springTransition(config: SpringConfig): {
  type: "spring";
  stiffness: number;
  damping: number;
  mass: number;
} {
  return { type: "spring", stiffness: config.stiffness, damping: config.damping, mass: config.mass };
}

/**
 * The fixed durations and easings of the pre-token `motion` presets
 * (`motionConfig.ts`), in seconds and cubic-bezier control points as
 * `motion` takes them.
 */
export const MOTION_PRESETS = {
  control: { duration: 0.18, ease: [0.22, 1, 0.36, 1] as [number, number, number, number] },
  utility: { duration: 0.26, ease: [0.16, 1, 0.3, 1] as [number, number, number, number] },
} as const;
