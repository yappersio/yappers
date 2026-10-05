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
import { withCatalogImage } from "../../../ui/art/catalogImages";
import { CATALOG_SIZE,type CatalogImageId } from "../../../ui/art/catalogModel";
import { rasterizeSvg } from "../../../ui/art/artRaster";
import { fnv1a32, mulberry32 } from "../../../ui/art/seed";
import { releaseBakeSurface } from "../../../ui/portal/bakeSurfaceScope";
import { lineColor } from "../palettes";

// ---------------------------------------------------------------------------
// Framing: `<Place id focus zoom lite/>` of the mockup.

/** The artworks' aspect (2944 x 1648). */
export const PLACE_ASPECT = CATALOG_SIZE.w/CATALOG_SIZE.h;

export interface Framing {
  /** Focus point in fractions of the art. */
  fx: number;
  fy: number;
  zoom: number;
}

export type FramingUse = "world" | "port" | "banner" | "stage" | "onboarding";

const CENTRED: Framing = { fx: 0.5, fy: 0.5, zoom: 1 };

export function framingOf(_place:PlaceRef,_use:FramingUse):Framing {return CENTRED;}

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
  if (!model.key.startsWith("gen:") || model.catalog !== null) return model.accentHue;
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
// Catalog regions borrow the URL-keyed master only through their snapshot lifetime.
type Ctx=CanvasRenderingContext2D;
function surface(width:number,height:number):{canvas:HTMLCanvasElement;ctx:Ctx} {
  const canvas=document.createElement("canvas");canvas.width=Math.max(1,Math.round(width));canvas.height=Math.max(1,Math.round(height));
  const ctx=canvas.getContext("2d");if(ctx===null){releaseBakeSurface(canvas);throw new Error("No 2D canvas");}return {canvas,ctx};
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

/** Owner-authored images need no legacy lamp/grid/mask grade. Returned backing belongs to the consumer. */
export async function paintCatalogRegion(id:CatalogImageId,region:RegionSpec):Promise<HTMLCanvasElement> {
  const {canvas,ctx}=regionSurface(region);const {art}=region;
  try {
    await withCatalogImage(id,"night-dark",(image)=>ctx.drawImage(image,art.left,art.top,art.width,art.height),region.w*region.dpr<=320&&region.h*region.dpr<=180);
    return canvas;
  } catch(error){releaseBakeSurface(canvas);throw error;}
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
