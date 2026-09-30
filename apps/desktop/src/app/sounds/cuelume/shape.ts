// How a cue bends to the interaction that played it (cuelume 0.2.4, MIT, (c) 2026 Daniel Belyi;
// see `recipes.ts`), trimmed to what the app's cues use:
//
//   cue + emphasis + direction + cadence = rendered sound
//
// A shape scales a recipe's pitch, level and length, plus its bright layers (centred at or above
// BRIGHT_HZ). Every factor is curated and clamped, so a cue always stays recognisably itself and
// a play with no direction leaves the canonical sound untouched.

import type { CueName, Emphasis, SoundLayer } from "./recipes";

/** Which way it moved: `back` plays a toggle or a navigation backwards and a select lower. */
export type Direction = "forward" | "back";

/** What one play scales; `sweep` is 1, or -1 to play a cue's glides backwards. */
export interface Shape {
  pitch: number;
  level: number;
  length: number;
  bright: number;
  sweep: number;
}

const IDENTITY: Shape = { pitch: 1, level: 1, length: 1, bright: 1, sweep: 1 };
const BRIGHT_HZ = 2500;

/**
 * How much the action matters. Most of the difference is the arrangement (which layers play, see
 * `arrangement`); this shape only leans on it.
 */
const EMPHASIS: Record<Emphasis, Partial<Shape>> = {
  subtle: { level: 0.8, length: 0.85, bright: 0.75 },
  normal: {},
  strong: { pitch: 0.98, level: 1.08, length: 1.2, bright: 1.1 },
};

const RANK: Record<Emphasis, number> = { subtle: 0, normal: 1, strong: 2 };

/** `select`: a later option rises, an earlier one falls. Perceptible, never melodic. */
const DIRECTION_STEP = 0.05;

/** Repeats closer than FAST_MS play fully lightened; slower than SLOW_MS, not at all. */
const FAST_MS = 70;
const SLOW_MS = 220;
const CADENCE_CUES: ReadonlySet<CueName> = new Set<CueName>([
  "select",
  "tap",
  "toggle",
  "navigate",
]);

/** Going back plays these cues' glides backwards, so they fall. */
const REVERSIBLE: ReadonlySet<CueName> = new Set<CueName>(["navigate", "toggle"]);

/** The layers an emphasis plays: subtle strips ornament, strong adds its own layer. */
export function arrangement(layers: SoundLayer[], emphasis: Emphasis): SoundLayer[] {
  return layers.filter((layer) => RANK[emphasis] >= RANK[layer.from ?? "subtle"]);
}

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));

function cadence(sinceLastMs: number): Partial<Shape> {
  const speed = clamp((SLOW_MS - sinceLastMs) / (SLOW_MS - FAST_MS), 0, 1);
  return { level: 1 - 0.22 * speed, length: 1 - 0.25 * speed, bright: 1 - 0.2 * speed };
}

/** The combined shape for one play of `cue`. */
export function shapeFor(
  cue: CueName,
  direction: Direction | undefined,
  emphasis: Emphasis,
  sinceLastMs: number,
): Shape {
  const parts: Partial<Shape>[] = [EMPHASIS[emphasis]];
  if (CADENCE_CUES.has(cue)) parts.push(cadence(sinceLastMs));
  if (cue === "select" && direction !== undefined) {
    parts.push({ pitch: 1 + DIRECTION_STEP * (direction === "forward" ? 1 : -1) });
  }
  if (REVERSIBLE.has(cue) && direction === "back") parts.push({ sweep: -1 });
  const shape = { ...IDENTITY };
  for (const part of parts) {
    for (const key of Object.keys(part) as (keyof Shape)[]) shape[key] *= part[key] ?? 1;
  }
  return shape;
}

/** What `shape` does to one layer, bounded so no play can run away with a cue. */
export function layerFactors(
  layer: SoundLayer,
  shape: Shape,
): { pitch: number; gain: number; length: number } {
  const frequency = layer.kind === "tone" ? layer.frequency : layer.filterFrequency;
  const gain = shape.level * (frequency >= BRIGHT_HZ ? shape.bright : 1);
  return {
    pitch: clamp(shape.pitch, 0.75, 1.25),
    gain: clamp(gain, 0, 1.5),
    length: clamp(shape.length, 0.6, 1.6),
  };
}
