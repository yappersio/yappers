// The skyline bar's geometry and art (design-system 4.5 "Shell"; the
// mockup's "SKYLINE BAR"): the fisheye horizon, the landmark pitch, the
// lower bar's far and near pixel cities on their ground (`barArtSVG`,
// drawn with the mockup's seed so 1440 px reproduces it cell for cell), and
// the drifting clouds. Cells are one `--hub-px` (2 CSS px at 100 %), so the
// art stays whole device pixels at every scale.

import { lcg, PixelGrid } from "../art/pixelArt";
import type { CloudKind } from "../art/sprites";
import type { PixelLook } from "../palettes";

/** The bar's height (`--hub-layout-chrome-h`) and where its art starts (the lower 44 px). */
export const BAR_H = 84;
const ART_TOP = 40;

/** The first landmark's centre and the pitch between landmarks (the mockup's `BAR_ITEMS`). */
export const LANDMARK_FIRST_X = 316;
export const LANDMARK_PITCH = 96;

/** The horizon's y at `x` in a bar `width` wide: 60 px at the centre, 64 at the edges (the fisheye). */
export function horizonY(x: number, width: number): number {
  const half = width / 2;
  return 60 + 2 * Math.round(2 * ((x - half) / half) ** 2);
}

const CITY: Readonly<Record<PixelLook, { far: string; near: string; glint: string; edge: string; ground: readonly string[] }>> = {
  "pixel-light": { far: "#6ea3d4", near: "#5189c0", glint: "#a9d0f0", edge: "#3a769b", ground: ["#2b6689", "#1f4e6b", "#8f4d38", "#25597a"] },
  "pixel-dark": { far: "#1b3a5c", near: "#142c47", glint: "#ffd66e", edge: "#1e4c6b", ground: ["#163a55", "#0a1a2b", "#8f4d38", "#0f2c42"] },
};

/**
 * The lower bar's art for a bar `width` CSS px wide: the far haze city, the
 * near city with its glints, and the ground with rooftop texture, on the
 * fisheye horizon (the mockup's `barArtSVG`, seed 7).
 */
export function barArtGrid(width: number, cell: number, look: PixelLook): PixelGrid {
  const w = Math.ceil(width / cell);
  const h = Math.ceil((BAR_H - ART_TOP) / cell);
  const grid = new PixelGrid(w, h);
  const colours = CITY[look];
  const random = lcg(7);
  const hz = (column: number) => Math.round((horizonY(column * cell, width) - ART_TOP) / cell);
  let x = 0;
  while (x < w) {
    const bw = 2 + Math.floor(random() * 6);
    const bh = 2 + Math.floor(random() * 7);
    for (let column = x; column < Math.min(w, x + bw); column += 1) grid.rect(column, hz(column) - bh, 1, bh, colours.far);
    x += bw + (random() < 0.25 ? 1 : 0);
  }
  x = 0;
  while (x < w) {
    const bw = 2 + Math.floor(random() * 5);
    const bh = 1 + Math.floor(random() * 4);
    for (let column = x; column < Math.min(w, x + bw); column += 1) grid.rect(column, hz(column) - bh, 1, bh, colours.near);
    if (random() < 0.5) grid.set(x + 1, hz(x + 1) - bh + 1, colours.glint);
    x += bw;
  }
  const [speck, shade, brick, ground] = colours.ground;
  for (let column = 0; column < w; column += 1) {
    const top = hz(column);
    grid.set(column, top, colours.edge);
    for (let y = top + 1; y < h; y += 1) {
      const r = random();
      grid.set(column, y, r < 0.05 ? speck : r < 0.085 ? shade : r < 0.089 ? brick : ground);
    }
  }
  return grid;
}

/** A cloud of the bar: its sprite, row, drift length and delay (the mockup's `cl` table). */
export interface CloudSpec {
  kind: CloudKind;
  y: number;
  seconds: number;
  delaySeconds: number;
}

/** The bar's five clouds: `[kind, y, delay, duration]` with delays `d * 1.7 - i * 11` s. */
export const BAR_CLOUDS: readonly CloudSpec[] = (
  [
    ["c", 8, 0, 190],
    ["a", 14, -70, 150],
    ["b", 26, -120, 120],
    ["a", 4, -30, 170],
    ["b", 18, -95, 140],
  ] as const
).map(([kind, y, delay, seconds], index) => ({ kind, y, seconds, delaySeconds: delay * 1.7 - index * 11 }));

/** The clouds' drift steps (`steps(850, jump-none)`): whole pixels on the way across. */
export const CLOUD_STEPS = 850;
/** Where a cloud enters and leaves, relative to the bar's width. */
export const CLOUD_ENTER_PAST = 20;
export const CLOUD_LEAVE_AT = -240;

/**
 * A drifting cloud's x at the loop's start (its delay into its crossing):
 * the static pose under reduced motion, and the pose before the loop runs.
 */
export function cloudPose(from: number, to: number, seconds: number, delaySeconds: number): number {
  const into = (((-delaySeconds % seconds) + seconds) % seconds) / seconds;
  return Math.round(from + (to - from) * into);
}
