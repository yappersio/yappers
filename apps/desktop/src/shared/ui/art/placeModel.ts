// The place model (design-system 11.4): a look-independent description of a
// place, derived purely from its `PlaceRef`, which every experience renders
// in its own style. Each feature draws from its own sub-seed, and a variant
// shifts every sub-seed and the archetype weighting, so the four variants of
// one Space are four clearly different scenes (their archetypes differ).
// The two artworks have fixed models used only for metadata.

import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import type { PlaceModel } from "../../theme/themePack";
import { ARCHETYPE_LANDMARKS, type LandmarkKind } from "./landmarks";
import { between, intBetween, pick, pickWeighted, subRandom } from "./seed";

export type Archetype = "harbor" | "old-city" | "highrise" | "hillside" | "fjord" | "desert" | "lakeside" | "plateau";
export type RoofStyle = "flat" | "gabled" | "domed" | "stepped";
export type SkylineDepth = "far" | "mid" | "near";

/** Building geometry in fractions: `x` and `w` of the width, `h` of the height. */
export interface Building {
  x: number;
  w: number;
  h: number;
  roof: RoofStyle;
  /** A per-building seed for window patterns. */
  seed: number;
}

export interface SkylineLayer {
  depth: SkylineDepth;
  windowDensity: number;
  buildings: readonly Building[];
}

/** A ridgeline from summed sines: y = baseY + sum(amplitude * sin(frequency * x * 2pi + phase)). */
export interface Ridge {
  baseY: number;
  waves: readonly { amplitude: number; frequency: number; phase: number }[];
}

declare module "../../theme/themePack" {
  interface PlaceModel {
    /** `placeKey(ref)`: the cache key of this place. */
    key: string;
    archetype: Archetype;
    /** `x` 0.28 to 0.72 of the width, `height` 0.34 to 0.58 of the height. */
    landmark: { kind: LandmarkKind; x: number; height: number };
    /** 0.55 to 0.68 of the height. */
    horizonY: number;
    layers: readonly [SkylineLayer, SkylineLayer, SkylineLayer];
    /** Shore line `y` (fraction of the height) and its curvature (-1 to 1). */
    water: { shoreY: number; curvature: number } | null;
    relief: readonly Ridge[] | null;
    details: { boats: number; cranes: number; trees: number; bridge: boolean; viaduct: boolean };
    /** 0 to 359; renderers use it for roofs, lights or signs within their palette rules. */
    accentHue: number;
    variant: 0 | 1 | 2 | 3;
    /** The artwork's metadata (design-system 11.4), or null for a generated place. */
    artwork: { id: "tokyo" | "istanbul"; latitude: number; longitude: number } | null;
  }
}

export const ARCHETYPE_WEIGHTS: Readonly<Record<Archetype, number>> = {
  harbor: 18,
  "old-city": 18,
  highrise: 16,
  hillside: 12,
  fjord: 10,
  desert: 8,
  lakeside: 10,
  plateau: 8,
};

const WATER_ARCHETYPES: ReadonlySet<Archetype> = new Set(["harbor", "fjord", "lakeside"]);
const RELIEF_ARCHETYPES: ReadonlySet<Archetype> = new Set(["fjord", "hillside", "desert", "plateau"]);

const ROOF_MIX: Readonly<Record<Archetype, Readonly<Record<RoofStyle, number>>>> = {
  harbor: { flat: 4, gabled: 4, domed: 0, stepped: 1 },
  "old-city": { flat: 2, gabled: 3, domed: 3, stepped: 1 },
  highrise: { flat: 6, gabled: 0, domed: 0, stepped: 3 },
  hillside: { flat: 1, gabled: 6, domed: 1, stepped: 1 },
  fjord: { flat: 2, gabled: 6, domed: 0, stepped: 0 },
  desert: { flat: 6, gabled: 0, domed: 3, stepped: 2 },
  lakeside: { flat: 2, gabled: 5, domed: 1, stepped: 2 },
  plateau: { flat: 5, gabled: 2, domed: 1, stepped: 2 },
};

/** Height multipliers per archetype (a highrise skyline stands taller than a hill town). */
const HEIGHT_SCALE: Readonly<Record<Archetype, number>> = {
  harbor: 1,
  "old-city": 0.85,
  highrise: 1.6,
  hillside: 0.8,
  fjord: 0.75,
  desert: 0.7,
  lakeside: 0.85,
  plateau: 0.9,
};

const LAYER_SPECS: ReadonlyArray<{ depth: SkylineDepth; count: [number, number]; height: [number, number] }> = [
  { depth: "far", count: [30, 60], height: [0.06, 0.16] },
  { depth: "mid", count: [24, 45], height: [0.08, 0.24] },
  { depth: "near", count: [18, 32], height: [0.1, 0.3] },
];

const ARTWORKS = {
  tokyo: { archetype: "highrise", landmark: "lattice-tower", latitude: 35.6586, longitude: 139.7454 },
  istanbul: { archetype: "old-city", landmark: "dome-minarets", latitude: 41.0086, longitude: 28.9802 },
} as const;

/** The cache key of a place. */
export function placeKey(ref: PlaceRef): string {
  return ref.kind === "artwork" ? `artwork:${ref.id}` : `gen:${ref.seed}:${ref.variant}`;
}

/** Every sub-seed of a variant hashes under this prefix; variant 0 is the bare seed. */
function variantSeed(seed: string, variant: number): string {
  return variant === 0 ? seed : `${seed}#${variant}`;
}

/** The archetype of each variant: weighted, never one a lower variant already took. */
export function variantArchetype(seed: string, variant: 0 | 1 | 2 | 3): Archetype {
  const taken = new Set<Archetype>();
  let archetype: Archetype = "harbor";
  for (let index = 0; index <= variant; index += 1) {
    const weights = { ...ARCHETYPE_WEIGHTS };
    for (const used of taken) weights[used] = 0;
    archetype = pickWeighted(subRandom(variantSeed(seed, index), "archetype"), weights);
    taken.add(archetype);
  }
  return archetype;
}

function buildLayer(seed: string, archetype: Archetype, index: number): SkylineLayer {
  const spec = LAYER_SPECS[index];
  const random = subRandom(seed, `skyline:${spec.depth}`);
  const count = intBetween(random, spec.count[0], spec.count[1]);
  const scale = HEIGHT_SCALE[archetype];
  const buildings: Building[] = [];
  const slot = 1 / count;
  for (let item = 0; item < count; item += 1) {
    const w = slot * between(random, 0.55, 1.25);
    const x = item * slot + between(random, -0.2, 0.2) * slot;
    const h = Math.min(0.9, between(random, spec.height[0], spec.height[1]) * scale);
    buildings.push({ x, w, h, roof: pickWeighted(random, ROOF_MIX[archetype]), seed: Math.floor(random() * 0xffffffff) });
  }
  return { depth: spec.depth, windowDensity: between(random, 0.1, 0.35), buildings };
}

function buildRelief(seed: string): Ridge[] {
  const random = subRandom(seed, "relief");
  const count = intBetween(random, 2, 3);
  return Array.from({ length: count }, (_, index) => ({
    baseY: 0.42 + index * 0.06 + between(random, -0.03, 0.03),
    waves: Array.from({ length: 3 }, () => ({
      amplitude: between(random, 0.01, 0.06),
      frequency: between(random, 0.5, 3.5),
      phase: between(random, 0, Math.PI * 2),
    })),
  }));
}

function derive(seed: string, key: string, variant: 0 | 1 | 2 | 3, archetype: Archetype, landmarkKind: LandmarkKind | null): PlaceModel {
  const landmarkRandom = subRandom(seed, "landmark");
  const kind = landmarkKind ?? pick(landmarkRandom, ARCHETYPE_LANDMARKS[archetype]);
  const hasWater = WATER_ARCHETYPES.has(archetype) || subRandom(seed, "water")() < 0.25;
  const waterRandom = subRandom(seed, "water:shape");
  const detailRandom = subRandom(seed, "details");
  const horizonY = between(subRandom(seed, "horizon"), 0.55, 0.68);
  return {
    key,
    archetype,
    landmark: { kind, x: between(landmarkRandom, 0.28, 0.72), height: between(landmarkRandom, 0.34, 0.58) },
    horizonY,
    layers: [buildLayer(seed, archetype, 0), buildLayer(seed, archetype, 1), buildLayer(seed, archetype, 2)],
    water: hasWater
      ? { shoreY: Math.min(0.92, horizonY + between(waterRandom, 0.06, 0.18)), curvature: between(waterRandom, -1, 1) }
      : null,
    relief: RELIEF_ARCHETYPES.has(archetype) ? buildRelief(seed) : null,
    details: {
      boats: archetype === "harbor" ? intBetween(detailRandom, 2, 6) : 0,
      cranes: archetype === "harbor" ? intBetween(detailRandom, 1, 3) : 0,
      trees: archetype === "hillside" || archetype === "lakeside" ? intBetween(detailRandom, 8, 24) : 0,
      bridge: (archetype === "harbor" || archetype === "fjord") && kind !== "suspension-bridge" && detailRandom() < 0.5,
      viaduct: archetype === "highrise" && detailRandom() < 0.4,
    },
    accentHue: Math.floor(subRandom(seed, "accent")() * 360),
    variant,
    artwork: null,
  };
}

/** The model of a place; pure and deterministic. */
export function derivePlace(ref: PlaceRef): PlaceModel {
  const key = placeKey(ref);
  if (ref.kind === "artwork") {
    const artwork = ARTWORKS[ref.id];
    const model = derive(key, key, 0, artwork.archetype, artwork.landmark);
    return {
      ...model,
      artwork: { id: ref.id, latitude: artwork.latitude, longitude: artwork.longitude },
    };
  }
  return derive(variantSeed(ref.seed, ref.variant), key, ref.variant, variantArchetype(ref.seed, ref.variant), null);
}
