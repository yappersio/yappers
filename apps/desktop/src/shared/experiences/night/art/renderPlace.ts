// Night Transit places (design-system 4.2, 11.6), ported from the concept
// mockup (docs/design/mockups/night/index.html, "PLACES"):
//
// - `drawnSvg` / `renderPlace`: a generated place as the mockup's drawn
//   blue-hour city (an SVG string: sky ramp, horizon haze, stars, a moon,
//   three skyline steps with lit windows, a viaduct), in the hue of the
//   Space's line.
// - The blue-hour grade of the two artworks, with the mockup's numbers,
//   painted in two steps: masters once per artwork (the lite grade: base
//   filter, blue multiply, night sky, the landmark lamp through the mockup's
//   own colour matrix as a canvas filter; and the window lights before their
//   grid), then any region from them (the glow and landmark glows screened,
//   the lights broken into the 2 px window grid at the region's pixels). The
//   bake queue in portal/layers.ts runs these at idle, one piece per idle
//   callback; nothing here is called from an input, resize or transition frame.
//
// No words are drawn. Raw colours are allowed in this module (plan 6.6).

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import type { LookId } from "../../../theme/experiences";
import type { PlaceModel } from "../../../theme/themePack";
import { ARTWORK_SOURCE } from "../../../ui/art/artworks";
import { decodeImage, rasterizeSvg } from "../../../ui/art/artRaster";
import { fnv1a32, mulberry32 } from "../../../ui/art/seed";
import { createBakeSurfaceScope, releaseBakeSurface } from "../../../ui/portal/bakeSurfaceScope";
import { lineColor } from "../palettes";

// ---------------------------------------------------------------------------
// Framing: `<Place id focus zoom lite/>` of the mockup.

/** The artworks' aspect (2944 x 1648). */
export const PLACE_ASPECT = 1.78641;

export interface Framing {
  /** Focus point in fractions of the art. */
  fx: number;
  fy: number;
  zoom: number;
}

export type FramingUse = "world" | "port" | "banner" | "stage" | "onboarding";

const CENTRED: Framing = { fx: 0.5, fy: 0.5, zoom: 1 };

/** The mockup's framings of its two artwork places (SPACES.tokyo, SPACES.istanbul). */
const ARTWORK_FRAMING: Readonly<Record<"tokyo" | "istanbul", Readonly<Record<FramingUse, Framing>>>> = {
  tokyo: {
    world: CENTRED,
    port: { fx: 0.66, fy: 0.3, zoom: 2.6 },
    banner: { fx: 0.544, fy: 0.265, zoom: 2.3 },
    stage: { fx: 0.6, fy: 0.36, zoom: 1.35 },
    onboarding: { fx: 0.6, fy: 0.5, zoom: 1 },
  },
  istanbul: {
    world: CENTRED,
    port: { fx: 0.575, fy: 0.52, zoom: 3.2 },
    banner: { fx: 0.56, fy: 0.52, zoom: 2.2 },
    stage: { fx: 0.56, fy: 0.5, zoom: 1.4 },
    onboarding: CENTRED,
  },
};

export function framingOf(place: PlaceRef, use: FramingUse): Framing {
  return place.kind === "artwork" ? ARTWORK_FRAMING[place.id][use] : CENTRED;
}

/** The art canvas inside a `w` x `h` box: it keeps the art's aspect, covers the box and centres the focus, clamped. */
export function placeBox(w: number, h: number, framing: Framing): { left: number; top: number; width: number; height: number } {
  const height = Math.max(h, w / PLACE_ASPECT) * framing.zoom;
  const width = height * PLACE_ASPECT;
  const clamp = (value: number, min: number) => Math.min(0, Math.max(min, value));
  return {
    left: clamp(w / 2 - framing.fx * width, w - width),
    top: clamp(h / 2 - framing.fy * height, h - height),
    width,
    height,
  };
}

// ---------------------------------------------------------------------------
// The artworks' life layers (beacons and light trails), in the art's box.

export interface Trail {
  /** A quadratic path in a 100 x 56 box: start, control, end. */
  from: readonly [number, number];
  control: readonly [number, number];
  to: readonly [number, number];
  /** The dash length in path units (the path is 100 long). */
  len: number;
  /** Seconds per run and the run's offset. */
  dur: number;
  delay: number;
  color: string;
  /** Stroke width in box units. */
  width: number;
}

export interface PlaceLife {
  /** Beacons at (x %, y %) of the art. */
  beacons: readonly (readonly [number, number])[];
  trails: readonly Trail[];
}

export const ARTWORK_LIFE: Readonly<Record<"tokyo" | "istanbul", PlaceLife>> = {
  tokyo: {
    beacons: [
      [69.15, 0.9],
      [3.8, 32.4],
    ],
    trails: [
      { from: [-6, 45], control: [18, 38.6], to: [41, 35.2], len: 3.6, dur: 11, delay: -3, color: "#FFE3BC", width: 0.2 },
      { from: [106, 31.5], control: [90, 28.4], to: [73, 27.6], len: 3, dur: 15, delay: -9, color: "#C8F6FF", width: 0.16 },
      { from: [-6, 27.5], control: [14, 24], to: [36, 22.4], len: 2.2, dur: 17, delay: -1, color: "#FFD9A8", width: 0.13 },
    ],
  },
  istanbul: {
    beacons: [
      [31, 59.8],
      [52.15, 40.9],
      [54, 41.5],
      [64.65, 42.2],
      [65.85, 41.5],
      [15, 57.2],
    ],
    trails: [
      { from: [101, 49.2], control: [82, 47.2], to: [63, 49.6], len: 1.2, dur: 30, delay: -6, color: "#FFD29A", width: 0.32 },
      { from: [40, 47.8], control: [60, 46.6], to: [84, 45.4], len: 3.2, dur: 13, delay: -9, color: "#FFE7C8", width: 0.18 },
    ],
  },
};

/** The beacon lamp and the trails' glow (the mockup's `.place__beacon`, `.place__life`). */
export const LIFE_COLORS = {
  beacon: "#ff4a4a",
  beaconGlow: "0 0 5px 1px rgba(255,70,70,.9), 0 0 14px 4px rgba(255,60,60,.4)",
  trailGlow: "0 0 2px rgba(255,220,170,.95), 0 0 6px rgba(255,170,90,.5)",
  placeBackground: "#04060e",
} as const;

// ---------------------------------------------------------------------------
// The drawn city (SVG).

function hsl(h: number, s: number, l: number): string {
  return `hsl(${h} ${s}% ${l}%)`;
}

/** The hue of a hex colour, 0 to 359. */
function hueOf(hex: string): number {
  const n = Number.parseInt(hex.slice(1), 16);
  const r = ((n >> 16) & 255) / 255;
  const g = ((n >> 8) & 255) / 255;
  const b = (n & 255) / 255;
  const max = Math.max(r, g, b);
  const delta = max - Math.min(r, g, b);
  if (delta === 0) return 0;
  const hue = max === r ? ((g - b) / delta) % 6 : max === g ? (b - r) / delta + 2 : (r - g) / delta + 4;
  return Math.round((hue * 60 + 360) % 360);
}

/**
 * A drawn city's hue: its Space's line (the mockup's Hub Dev violet city on
 * the violet line), from the place's seed, which is the Space id for a
 * Space's default place; any other place keeps the model's accent hue.
 */
function drawnHue(model: PlaceModel): number {
  if (!model.key.startsWith("gen:") || model.artwork !== null) return model.accentHue;
  const seed = model.key.slice(4, model.key.lastIndexOf(":"));
  return hueOf(lineColor(seed, { kind: "generated", seed, variant: 0 }));
}

/**
 * The mockup's `drawnSVG`: a 1600 x 900 blue-hour city in the place's hue.
 * `lite` (portholes) leaves out the stars, windows and the train.
 */
export function drawnSvg(model: PlaceModel, lite: boolean): string {
  const r = mulberry32(fnv1a32(`${model.key}:night`));
  const h = drawnHue(model);
  const h2 = (h + 34) % 360;
  let stars = "";
  let far = "";
  let farWin = "";
  let mid = "";
  let win = "";
  let near = "";
  if (!lite) {
    for (let i = 0; i < 110; i += 1) {
      stars += `<circle cx="${(r() * 1600).toFixed(0)}" cy="${(r() * 460).toFixed(0)}" r="${(0.5 + r() * 1.3).toFixed(1)}" opacity="${(0.15 + r() * 0.6).toFixed(2)}"/>`;
    }
  }
  for (let x = -10; x < 1610; ) {
    const w = 26 + r() * 60;
    const hh = 40 + r() * 150;
    far += `<rect x="${x.toFixed(0)}" y="${(640 - hh).toFixed(0)}" width="${w.toFixed(0)}" height="${(hh + 260).toFixed(0)}"/>`;
    if (!lite) {
      for (let wy = 640 - hh + 8; wy < 700; wy += 11) {
        for (let wx = x + 5; wx < x + w - 5; wx += 8) {
          if (r() < 0.12) farWin += `<rect x="${wx.toFixed(0)}" y="${wy.toFixed(0)}" width="3" height="4"/>`;
        }
      }
    }
    x += w + 1 + r() * 5;
  }
  for (let x = -10; x < 1610; ) {
    const w = 50 + r() * 90;
    const hh = 110 + r() * 230;
    mid += `<rect x="${x.toFixed(0)}" y="${(730 - hh).toFixed(0)}" width="${w.toFixed(0)}" height="${(hh + 200).toFixed(0)}"/>`;
    if (!lite) {
      for (let wy = 730 - hh + 12; wy < 760; wy += 14) {
        for (let wx = x + 8; wx < x + w - 8; wx += 11) {
          if (r() < 0.2) {
            win += `<rect x="${wx.toFixed(0)}" y="${wy.toFixed(0)}" width="4" height="6" opacity="${(0.55 + r() * 0.45).toFixed(2)}"/>`;
          }
        }
      }
    }
    x += w + 3 + r() * 10;
  }
  for (let x = -10; x < 1610; ) {
    const w = 80 + r() * 140;
    const hh = 26 + r() * 74;
    near += `<rect x="${x.toFixed(0)}" y="${(900 - hh).toFixed(0)}" width="${w.toFixed(0)}" height="${(hh + 20).toFixed(0)}" rx="2"/>`;
    if (!lite) {
      for (let wy = 900 - hh + 12; wy < 900; wy += 15) {
        for (let wx = x + 9; wx < x + w - 9; wx += 12) {
          if (r() < 0.14) win += `<rect x="${wx.toFixed(0)}" y="${wy.toFixed(0)}" width="4" height="6"/>`;
        }
      }
    }
    x += w + 6 + r() * 14;
  }
  let arches = "";
  for (let x = 0; x < 1600; x += 80) arches += `<rect x="${x + 70}" y="782" width="10" height="60"/>`;
  let train = "";
  if (!lite) {
    let cars = "";
    for (let i = 0; i < 16; i += 1) cars += `<rect x="${8 + i * 12.5}" y="772" width="7" height="4" rx="1" fill="#FFE7C2"/>`;
    train = `<g><rect x="0" y="770" width="210" height="9" rx="3" fill="${hsl(h, 40, 12)}"/>${cars}<rect x="206" y="772" width="6" height="5" rx="2" fill="#fff" opacity=".95"/></g>`;
  }
  const k = lite ? "l" : "f";
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1600 900" preserveAspectRatio="xMidYMax slice">` +
    `<defs><linearGradient id="sky-${k}" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${hsl(h, 70, 4)}"/><stop offset=".45" stop-color="${hsl(h, 55, 11)}"/><stop offset=".7" stop-color="${hsl(h2, 55, 22)}"/><stop offset=".86" stop-color="${hsl(h2, 70, 34)}"/></linearGradient>` +
    `<radialGradient id="hz-${k}" cx=".5" cy=".82" r=".6"><stop offset="0" stop-color="${hsl(h2, 90, 62)}" stop-opacity=".42"/><stop offset="1" stop-color="${hsl(h2, 90, 62)}" stop-opacity="0"/></radialGradient>` +
    `<radialGradient id="moon-${k}"><stop offset="0" stop-color="#fff4dc"/><stop offset=".22" stop-color="#ffe6b8" stop-opacity=".7"/><stop offset="1" stop-color="#ffe6b8" stop-opacity="0"/></radialGradient></defs>` +
    `<rect width="1600" height="900" fill="url(#sky-${k})"/><rect width="1600" height="900" fill="url(#hz-${k})"/><g fill="#fff">${stars}</g>` +
    `<circle cx="1160" cy="230" r="200" fill="url(#moon-${k})" opacity=".42"/><circle cx="1160" cy="230" r="38" fill="#fff1d2"/>` +
    `<g fill="${hsl(h, 38, 17)}">${far}</g><g fill="${hsl(h2, 80, 70)}" opacity=".45">${farWin}</g>` +
    `<g fill="${hsl(h, 45, 9)}">${mid}</g>` +
    `<g fill="${hsl(h, 45, 7)}"><rect x="0" y="778" width="1600" height="8"/>${arches}</g>${train}` +
    `<g fill="${hsl(h, 50, 4)}">${near}</g><g fill="#FFB45E" opacity=".85">${win}</g></svg>`
  );
}

/** The ArtKit's world renderer: the drawn city (artwork worlds are graded bitmaps, `paintArtworkRegion`). */
export function renderPlace(model: PlaceModel, _look: LookId, _size: { w: number; h: number }): string {
  return drawnSvg(model, false);
}

// ---------------------------------------------------------------------------
// The grade (canvas).

type Ctx = CanvasRenderingContext2D;

interface Ellipse {
  /** Radii in fractions of the box (CSS `ellipse 62% 8%`), or "farthest" for a bare circle. */
  rx: number | "farthest";
  ry?: number;
  /** Centre in fractions. */
  cx: number;
  cy: number;
  color: string;
  /** Where the colour reaches transparent, in fractions of the radius. */
  fade: number;
}

function withAlpha(color: string, alpha: number): string {
  const rgba = /^rgba?\((\d+),\s*(\d+),\s*(\d+)/.exec(color);
  if (rgba !== null) return `rgba(${rgba[1]}, ${rgba[2]}, ${rgba[3]}, ${alpha})`;
  const hex = /^#([0-9a-f]{6})$/i.exec(color);
  if (hex === null) return color;
  const n = Number.parseInt(hex[1], 16);
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${alpha})`;
}

function paintEllipse(ctx: Ctx, w: number, h: number, e: Ellipse): void {
  const cx = e.cx * w;
  const cy = e.cy * h;
  let rx: number;
  let ry: number;
  if (e.rx === "farthest") {
    rx = Math.max(Math.hypot(cx, cy), Math.hypot(w - cx, cy), Math.hypot(cx, h - cy), Math.hypot(w - cx, h - cy));
    ry = rx;
  } else {
    rx = e.rx * w;
    ry = (e.ry ?? e.rx) * h;
  }
  ctx.save();
  ctx.translate(cx, cy);
  ctx.scale(rx, ry);
  const gradient = ctx.createRadialGradient(0, 0, 0, 0, 0, 1);
  gradient.addColorStop(0, e.color);
  gradient.addColorStop(e.fade, withAlpha(e.color, 0));
  gradient.addColorStop(1, withAlpha(e.color, 0));
  ctx.fillStyle = gradient;
  ctx.fillRect(-cx / rx, -cy / ry, w / rx, h / ry);
  ctx.restore();
}

function vertical(ctx: Ctx, h: number, stops: readonly (readonly [number, string])[]): CanvasGradient {
  const gradient = ctx.createLinearGradient(0, 0, 0, h);
  for (const [offset, color] of stops) gradient.addColorStop(offset, color);
  return gradient;
}

interface ArtworkGrade {
  sky: readonly (readonly [number, string])[];
  glow: readonly Ellipse[];
  landmarks: readonly Ellipse[];
  /** The lights' vertical mask (transparent until `from`, opaque from `to`). */
  lightsFrom: number;
  lightsTo: number;
  /** Holes cut from the lights (radial masks: transparent inside `inner` of the radius). */
  holes: readonly { rx: number; ry: number; cx: number; cy: number; inner: number }[];
}

const NIGHT_SKY: readonly (readonly [number, string])[] = [
  [0, "rgba(2,3,12,.9)"],
  [0.12, "rgba(4,6,20,.7)"],
  [0.22, "rgba(8,10,34,.38)"],
  [0.29, "rgba(30,20,70,.1)"],
  [0.36, "rgba(30,20,70,0)"],
];

const GRADES: Readonly<Record<"tokyo" | "istanbul", ArtworkGrade>> = {
  tokyo: {
    sky: NIGHT_SKY,
    glow: [
      { rx: 0.62, ry: 0.08, cx: 0.5, cy: 0.285, color: "rgba(255,138,76,.5)", fade: 0.7 },
      { rx: 0.95, ry: 0.24, cx: 0.5, cy: 0.31, color: "rgba(123,97,255,.26)", fade: 0.7 },
    ],
    landmarks: [
      { rx: 0.04, ry: 0.045, cx: 0.668, cy: 0.22, color: "rgba(255,190,120,.35)", fade: 0.7 },
      { rx: 0.07, ry: 0.07, cx: 0.624, cy: 0.595, color: "rgba(255,190,120,.4)", fade: 0.7 },
      { rx: 0.14, ry: 0.26, cx: 0.61, cy: 0.62, color: "rgba(255,120,50,.16)", fade: 0.7 },
      { rx: 0.08, ry: 0.14, cx: 0.082, cy: 0.64, color: "rgba(69,227,255,.42)", fade: 0.72 },
      { rx: 0.14, ry: 0.2, cx: 0.1, cy: 0.86, color: "rgba(69,227,255,.14)", fade: 0.72 },
    ],
    lightsFrom: 0.27,
    lightsTo: 0.38,
    holes: [{ rx: 0.15, ry: 0.34, cx: 0.1, cy: 0.8, inner: 0.7 }],
  },
  istanbul: {
    sky: [
      [0, "rgba(2,3,12,.9)"],
      [0.18, "rgba(4,6,20,.72)"],
      [0.32, "rgba(8,10,34,.42)"],
      [0.41, "rgba(30,20,70,.12)"],
      [0.47, "rgba(30,20,70,0)"],
    ],
    glow: [
      { rx: 0.7, ry: 0.07, cx: 0.55, cy: 0.44, color: "rgba(255,138,76,.5)", fade: 0.7 },
      { rx: 1, ry: 0.22, cx: 0.5, cy: 0.45, color: "rgba(123,97,255,.24)", fade: 0.7 },
    ],
    landmarks: [
      { rx: 0.034, ry: 0.036, cx: 0.59, cy: 0.464, color: "rgba(255,214,160,.5)", fade: 0.75 },
      { rx: 0.08, ry: 0.08, cx: 0.575, cy: 0.49, color: "rgba(255,200,130,.32)", fade: 0.7 },
      { rx: 0.16, ry: 0.12, cx: 0.57, cy: 0.53, color: "rgba(255,150,70,.18)", fade: 0.7 },
      { rx: 0.03, ry: 0.09, cx: 0.31, cy: 0.71, color: "rgba(255,170,96,.25)", fade: 0.7 },
      { rx: 0.3, ry: 0.09, cx: 0.82, cy: 0.8, color: "rgba(69,227,255,.1)", fade: 0.7 },
      { rx: 0.06, ry: 0.11, cx: 0.144, cy: 0.84, color: "rgba(69,227,255,.42)", fade: 0.72 },
    ],
    lightsFrom: 0.42,
    lightsTo: 0.5,
    holes: [
      { rx: 0.12, ry: 0.26, cx: 0.15, cy: 0.9, inner: 0.7 },
      { rx: 0.036, ry: 0.046, cx: 0.59, cy: 0.456, inner: 0.8 },
    ],
  },
};

/** The lights' tint: `.place__lights i` of the mockup (multiplied onto the threshold copy). */
const LIGHT_TINTS: readonly Ellipse[] = [
  { rx: "farthest", cx: 0.46, cy: 0.48, color: "#ffd09a", fade: 0.2 },
  { rx: "farthest", cx: 0.78, cy: 0.6, color: "#ffe2b8", fade: 0.26 },
  { rx: "farthest", cx: 0.22, cy: 0.72, color: "#8fe9ff", fade: 0.22 },
];

const artworkImages = new Map<"tokyo" | "istanbul", Promise<HTMLImageElement>>();

function artworkImage(id: "tokyo" | "istanbul"): Promise<HTMLImageElement> {
  let image = artworkImages.get(id);
  if (image === undefined) {
    image = decodeImage(ARTWORK_SOURCE[id]);
    artworkImages.set(id, image);
    image.catch(() => artworkImages.delete(id));
  }
  return image;
}

function surface(width: number, height: number): { canvas: HTMLCanvasElement; ctx: Ctx } {
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(width));
  canvas.height = Math.max(1, Math.round(height));
  try {
    const ctx = canvas.getContext("2d");
    if (ctx === null) throw new Error("no 2D canvas");
    return { canvas, ctx };
  } catch (error) {
    releaseBakeSurface(canvas);
    throw error;
  }
}

/** The mockup's `#nt-lamp` filter, kept once in the document so a canvas filter can read it by url. */
export const LAMP_FILTER_ID = "hub-night-lamp";

function ensureLampFilter(doc: Document): void {
  if (doc.getElementById(LAMP_FILTER_ID) !== null) return;
  const ns = "http://www.w3.org/2000/svg";
  const svg = doc.createElementNS(ns, "svg");
  svg.setAttribute("width", "0");
  svg.setAttribute("height", "0");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  svg.style.position = "absolute";
  const filter = doc.createElementNS(ns, "filter");
  filter.setAttribute("id", LAMP_FILTER_ID);
  filter.setAttribute("x", "0");
  filter.setAttribute("y", "0");
  filter.setAttribute("width", "1");
  filter.setAttribute("height", "1");
  filter.setAttribute("color-interpolation-filters", "sRGB");
  const matrix = doc.createElementNS(ns, "feColorMatrix");
  matrix.setAttribute("type", "matrix");
  // Keeps only red and terracotta pixels (alpha = 5 (R - G) - .6 B - .35) and relights them sodium-warm.
  matrix.setAttribute("values", "1.1 .25 0 0 .02  .5 .38 0 0 0  .14 .08 0 0 0  5 -5 -.6 0 -.35");
  filter.append(matrix);
  svg.append(filter);
  doc.body.append(svg);
}

/** The artworks' masters are painted at this size (the artwork is 2944 x 1648). */
export const MASTER = { w: 2048, h: Math.round(2048 / PLACE_ASPECT) } as const;

/**
 * The lite grade of an artwork at master size: the base (darker, cooler,
 * more contrast), the blue-hour multiply, the night sky and the landmark lamp
 * (the mockup's colour matrix, screened at .92). The full grade adds the glow,
 * the landmark glows and the window lights per region (`paintArtworkRegion`).
 */
export async function paintLiteMaster(id: "tokyo" | "istanbul"): Promise<ImageBitmap> {
  const image = await artworkImage(id);
  ensureLampFilter(document);
  const grade = GRADES[id];
  const scratch = createBakeSurfaceScope(surface);
  try {
  const { canvas, ctx } = scratch.surface(MASTER.w, MASTER.h);
  const { w, h } = MASTER;
  ctx.filter = "brightness(.55) saturate(1.1) contrast(1.2)";
  ctx.drawImage(image, 0, 0, w, h);
  ctx.filter = "none";
  ctx.globalCompositeOperation = "multiply";
  ctx.globalAlpha = 0.95;
  ctx.fillStyle = vertical(ctx, h, [
    [0, "#1b2a8f"],
    [0.3, "#3b3fb0"],
    [0.6, "#34409a"],
    [1, "#1a2260"],
  ]);
  ctx.fillRect(0, 0, w, h);
  ctx.globalAlpha = 1;
  ctx.globalCompositeOperation = "source-over";
  ctx.fillStyle = vertical(ctx, h, grade.sky);
  ctx.fillRect(0, 0, w, h);
  ctx.globalCompositeOperation = "screen";
  ctx.globalAlpha = 0.92;
  ctx.filter = `url(#${LAMP_FILTER_ID})`;
  ctx.drawImage(image, 0, 0, w, h);
  ctx.filter = "none";
  ctx.globalAlpha = 1;
  ctx.globalCompositeOperation = "source-over";
  return await createImageBitmap(canvas);
  } finally {
    scratch.close();
  }
}

/**
 * An artwork's window lights at master size, before their window grid: the
 * threshold copy tinted sodium and neon (multiply), masked to the city (the
 * mockup's vertical mask) with its holes cut (destination-out). The 2 px grid
 * is applied per region, at the region's own pixels.
 */
export async function paintLightsMaster(id: "tokyo" | "istanbul"): Promise<ImageBitmap> {
  const image = await artworkImage(id);
  const grade = GRADES[id];
  const { w, h } = MASTER;
  const scratch = createBakeSurfaceScope(surface);
  try {
  const { canvas, ctx } = scratch.surface(w, h);
  ctx.filter = "grayscale(1) brightness(.8) contrast(12)";
  ctx.drawImage(image, 0, 0, w, h);
  ctx.filter = "none";
  const tint = scratch.surface(w, h);
  tint.ctx.fillStyle = vertical(tint.ctx, h, [
    [0, "#ffb45e"],
    [1, "#ff8a2a"],
  ]);
  tint.ctx.fillRect(0, 0, w, h);
  for (const ellipse of [...LIGHT_TINTS].reverse()) paintEllipse(tint.ctx, w, h, ellipse);
  ctx.globalCompositeOperation = "multiply";
  ctx.drawImage(tint.canvas, 0, 0);
  ctx.globalCompositeOperation = "destination-in";
  ctx.fillStyle = vertical(ctx, h, [
    [0, "rgba(0,0,0,0)"],
    [grade.lightsFrom, "rgba(0,0,0,0)"],
    [grade.lightsTo, "#000"],
    [1, "#000"],
  ]);
  ctx.fillRect(0, 0, w, h);
  // A hole is clear inside `inner` of its radius and ramps back to opaque at the rim.
  ctx.globalCompositeOperation = "destination-out";
  for (const hole of grade.holes) {
    ctx.save();
    ctx.translate(hole.cx * w, hole.cy * h);
    ctx.scale(hole.rx * w, hole.ry * h);
    const gradient = ctx.createRadialGradient(0, 0, 0, 0, 0, 1);
    gradient.addColorStop(0, "#000");
    gradient.addColorStop(hole.inner, "#000");
    gradient.addColorStop(1, "rgba(0,0,0,0)");
    ctx.fillStyle = gradient;
    ctx.beginPath();
    ctx.arc(0, 0, 1, 0, Math.PI * 2);
    ctx.fill();
    ctx.restore();
  }
  ctx.globalCompositeOperation = "source-over";
  return await createImageBitmap(canvas);
  } finally {
    scratch.close();
  }
}

/** The art canvas inside a region, in the region's CSS px. */
export interface ArtRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** A region of a place: the region's CSS size, where the art sits in it, and its pixel ratio. */
export interface RegionSpec {
  w: number;
  h: number;
  art: ArtRect;
  dpr: number;
}

function regionSurface(region: RegionSpec, make: typeof surface = surface): { canvas: HTMLCanvasElement; ctx: Ctx } {
  const target = make(region.w * region.dpr, region.h * region.dpr);
  try {
    target.ctx.scale(target.canvas.width / region.w, target.canvas.height / region.h);
    return target;
  } catch (error) {
    releaseBakeSurface(target.canvas);
    throw error;
  }
}

let gridTiles: { rows: HTMLCanvasElement; columns: HTMLCanvasElement } | null = null;

/** The mockup's 2 px window grid as two tiles: rows of 2 on and 2 off, columns of 2 on and 1 off. */
function windowGrid(): { rows: HTMLCanvasElement; columns: HTMLCanvasElement } {
  if (gridTiles !== null) return gridTiles;
  const rows = surface(1, 4);
  rows.ctx.fillStyle = "#000";
  rows.ctx.fillRect(0, 2, 1, 2);
  const columns = surface(3, 1);
  columns.ctx.fillStyle = "#000";
  columns.ctx.fillRect(0, 0, 2, 1);
  gridTiles = { rows: rows.canvas, columns: columns.canvas };
  return gridTiles;
}

/**
 * A region of an artwork place from its masters: the lite grade, then (full)
 * the screened glow and landmark glows and the window lights broken into the
 * 2 px grid at the region's own pixels (anchored like the mockup's masks: rows
 * from the art's foot, columns from its left edge).
 */
export function paintArtworkRegion(
  id: "tokyo" | "istanbul",
  masters: { lite: ImageBitmap; lights: ImageBitmap | null },
  region: RegionSpec,
): HTMLCanvasElement {
  const grade = GRADES[id];
  const { art } = region;
  const { canvas, ctx } = regionSurface(region);
  const scratch = createBakeSurfaceScope(surface);
  let returned = false;
  try {
  ctx.drawImage(masters.lite, art.left, art.top, art.width, art.height);
  if (masters.lights === null) {
    returned = true;
    return canvas;
  }
  ctx.save();
  ctx.translate(art.left, art.top);
  ctx.globalCompositeOperation = "screen";
  for (const ellipse of [...grade.glow].reverse()) paintEllipse(ctx, art.width, art.height, ellipse);
  for (const ellipse of [...grade.landmarks].reverse()) paintEllipse(ctx, art.width, art.height, ellipse);
  ctx.restore();
  const lights = regionSurface(region, scratch.surface);
  lights.ctx.drawImage(masters.lights, art.left, art.top, art.width, art.height);
  lights.ctx.imageSmoothingEnabled = false;
  lights.ctx.globalCompositeOperation = "destination-in";
  const grid = windowGrid();
  const rows = lights.ctx.createPattern(grid.rows, "repeat");
  const columns = lights.ctx.createPattern(grid.columns, "repeat");
  if (rows !== null && columns !== null) {
    rows.setTransform(new DOMMatrix().translateSelf(0, art.top + art.height));
    columns.setTransform(new DOMMatrix().translateSelf(art.left, 0));
    lights.ctx.fillStyle = rows;
    lights.ctx.fillRect(0, 0, region.w, region.h);
    lights.ctx.fillStyle = columns;
    lights.ctx.fillRect(0, 0, region.w, region.h);
  }
  ctx.globalCompositeOperation = "screen";
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.drawImage(lights.canvas, 0, 0);
  ctx.globalCompositeOperation = "source-over";
  returned = true;
  return canvas;
  } finally {
    scratch.close();
    // A successfully returned region belongs to its consumer through that consumer's snapshot.
    if (!returned) releaseBakeSurface(canvas);
  }
}

/** A region of a generated place: the drawn city rasterised at the art's size, placed in the region. */
export async function paintDrawnRegion(model: PlaceModel, lite: boolean, region: RegionSpec): Promise<HTMLCanvasElement> {
  const { art } = region;
  const city = await rasterizeSvg(drawnSvg(model, lite), art.width * region.dpr, art.height * region.dpr);
  let owned: HTMLCanvasElement | null = null;
  try {
    const { canvas, ctx } = regionSurface(region);
    owned = canvas;
    ctx.drawImage(city, art.left, art.top, art.width, art.height);
    return canvas;
  } catch (error) {
    if (owned !== null) releaseBakeSurface(owned);
    throw error;
  } finally {
    city.close();
  }
}
