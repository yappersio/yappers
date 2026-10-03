import { anatomyProps } from "../../../ui/anatomy";
// A sprite as inline SVG (the mockup's `spriteSVG`), one cell per
// `--hub-px` so it stays whole device pixels at every scale, and a pixel
// grid as a canvas of one pixel per cell shown `image-rendering: pixelated`
// at a cell snapped to whole device pixels (the mockup's `Grid.svg`). A
// landmark's lit cells are layers of their own by kind (`data-lit="blink"`
// or `"twinkle"`) so the skyline can blink them in steps on the compositor;
// everything here is decoration.

import { useLayoutEffect, useRef, type CSSProperties, type ReactNode } from "react";

import { gridPixels, spriteSize, type PixelGrid } from "../art/pixelArt";
import { BLINK, TWINKLE, type LandmarkSprite } from "../art/sprites";

interface Run {
  x: number;
  y: number;
  w: number;
  colour: string;
}

/** A sprite's horizontal runs, split into steady cells and the lit ones by kind. */
function spriteRuns(sprite: LandmarkSprite): { steady: Run[]; blink: Run[]; twinkle: Run[] } {
  const steady: Run[] = [];
  const blink: Run[] = [];
  const twinkle: Run[] = [];
  const lit = sprite.lit ?? {};
  sprite.rows.forEach((row, y) => {
    let x = 0;
    while (x < row.length) {
      const char = row[x];
      const colour = sprite.palette[char];
      if (char === "." || colour === undefined) {
        x += 1;
        continue;
      }
      let end = x + 1;
      while (end < row.length && row[end] === char) end += 1;
      const run = { x, y, w: end - x, colour: lit[char] ?? colour };
      (colour === BLINK ? blink : colour === TWINKLE ? twinkle : steady).push(run);
      x = end;
    }
  });
  return { steady, blink, twinkle };
}

function rects(runs: readonly Run[]) {
  return runs.map((run) => <rect key={`${run.x},${run.y}`} x={run.x} y={run.y} width={run.w} height={1} fill={run.colour} />);
}

export interface PixelSpriteProps {
  sprite: LandmarkSprite;
  /** CSS px per cell: a multiple of `--hub-px` (1 by default). */
  unit?: number;
  part?: string;
}

function layer(size: { w: number; h: number }, children: ReactNode, lit?: "blink" | "twinkle") {
  return (
    <svg
      {...anatomyProps("svg", {
"data-scope": "pixel-sprite",
"data-part": lit === undefined ? "cells" : "lit",
"data-lit": lit,
"viewBox": `0 0 ${size.w} ${size.h}`,
"shapeRendering": "crispEdges",
"aria-hidden": "true",
"focusable": "false"
})}
    >
      {children}
    </svg>
  );
}

/**
 * A sprite, `unit` pixel units per cell. Its lit cells are separate layers
 * over it (`data-lit`), so blinking animates a box's opacity, never an SVG
 * child's.
 */
export function PixelSprite({ sprite, unit = 1, part = "sprite" }: PixelSpriteProps) {
  const size = spriteSize(sprite);
  const runs = spriteRuns(sprite);
  const background = sprite.palette["."];
  const style = { "--_cells-w": size.w, "--_cells-h": size.h, "--_unit": unit } as CSSProperties;
  return (
    <span {...anatomyProps("span", {
"data-scope": "pixel-sprite",
"data-part": part,
"aria-hidden": "true",
"style": style
})}>
      {layer(
        size,
        <>
          {background !== undefined && <rect width={size.w} height={size.h} fill={background} />}
          {rects(runs.steady)}
        </>,
      )}
      {runs.blink.length > 0 && layer(size, rects(runs.blink), "blink")}
      {runs.twinkle.length > 0 && layer(size, rects(runs.twinkle), "twinkle")}
    </span>
  );
}

export interface PixelCanvasProps {
  grid: PixelGrid;
  /** CSS px per cell: a whole number of device pixels (`snappedCell`). */
  cell: number;
  part?: string;
  scope?: string;
}

/**
 * Paints `grid` onto `canvas`, one pixel per cell, and reports whether it
 * did. A grid with no cells (its box or the window not measured yet, a
 * width or height of 0) paints nothing, since `ImageData` refuses a zero
 * size: the canvas keeps its last bitmap until the settled size's grid
 * arrives. The bitmap is resized only here, as it is painted.
 */
export function paintPixelGrid(canvas: HTMLCanvasElement, grid: PixelGrid): boolean {
  if (!(grid.w > 0 && grid.h > 0)) return false;
  const ctx = canvas.getContext("2d");
  if (ctx === null) return false;
  canvas.width = grid.w;
  canvas.height = grid.h;
  ctx.putImageData(new ImageData(gridPixels(grid), grid.w, grid.h), 0, 0);
  return true;
}

/**
 * A grid as a canvas of one pixel per cell, shown `cell` CSS px per cell.
 * Callers hand it grids for settled sizes only (a measured box, or
 * `windowSizeStore`'s settled window), never one per resize tick.
 */
export function PixelCanvas({ grid, cell, part = "grid", scope = "pixel-grid" }: PixelCanvasProps) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    if (canvas.current !== null) paintPixelGrid(canvas.current, grid);
  }, [grid]);
  const style = { width: `${grid.w * cell}px`, height: `${grid.h * cell}px` } as CSSProperties;
  return <canvas ref={canvas} {...anatomyProps("canvas", {
"data-scope": scope,
"data-part": part,
"aria-hidden": "true",
"style": style
})} />;
}

/** A cell of `css` CSS px snapped to whole device pixels at `dpr`. */
export function snappedCell(css: number, dpr: number): number {
  return Math.max(1, Math.round(css * dpr)) / dpr;
}
