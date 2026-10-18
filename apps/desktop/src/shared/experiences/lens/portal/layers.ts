// The layers of Aperture's portals (design-system 4.3 "Portal", 5.3.3): the
// DOM the directors build hidden at Prepare -- the defocused Space being
// left, the veil, the bokeh, the view onto the destination (a rectangle
// clip in two axes around a round clip, holding the blurred copy and the
// focus disc with the sharp copy), the lens assembly (barrel, ribs,
// engraving, the nine blades inside the iris, the glass and its coating) and
// the caption pill -- and the small affine algebra that keeps every nested
// layer's transform a scale and a translation, so each is animated with
// transform and opacity only while its content stays where the camera puts
// it on screen. Raw values are allowed in this module (plan 6.6).

import type { TextureCache } from "../../../theme/themePack";
import { titleTextLang } from "../../../theme/userTextLang";
import { PORTAL_LAYER_ATTRIBUTE } from "../../../ui/portal/types";
import { syncAnatomy } from "../../../ui/anatomy";

// ---------------------------------------------------------------------------
// Scale-and-translate transforms: x' = a x + e, y' = d y + f.

export interface Affine {
  a: number;
  d: number;
  e: number;
  f: number;
}

export const IDENTITY: Affine = { a: 1, d: 1, e: 0, f: 0 };

/** `outer` after `inner`: the point goes through `inner` first. */
export function compose(outer: Affine, inner: Affine): Affine {
  return { a: outer.a * inner.a, d: outer.d * inner.d, e: outer.a * inner.e + outer.e, f: outer.d * inner.f + outer.f };
}

export function invert(m: Affine): Affine {
  return { a: 1 / m.a, d: 1 / m.d, e: -m.e / m.a, f: -m.f / m.d };
}

export function translateScale(x: number, y: number, sx: number, sy: number = sx): Affine {
  return { a: sx, d: sy, e: x, f: y };
}

/** A child's own transform for a wanted on-screen transform under a parent's on-screen one. */
export function local(parent: Affine, wanted: Affine): Affine {
  return compose(invert(parent), wanted);
}

const n = (value: number) => (Math.abs(value) < 1e-9 ? 0 : Math.round(value * 100_000) / 100_000);

/** The CSS of a transform (with `transform-origin: 0 0`). */
export function matrix(m: Affine): string {
  return `matrix(${n(m.a)}, 0, 0, ${n(m.d)}, ${n(m.e)}, ${n(m.f)})`;
}

// ---------------------------------------------------------------------------
// Layer DOM.

/** A layer of the portal root, built hidden (portal.css) with the pack's anatomy hooks. */
export function portalLayer(doc: Document, part: string): HTMLDivElement {
  const layer = doc.createElement("div");
  layer.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
  layer.setAttribute("aria-hidden", "true");
  layer.dataset.scope = "lens-portal";
  layer.dataset.part = part;
  syncAnatomy(layer);
  return layer;
}

/** A positioned box inside a layer, its transform about its top-left corner. */
export function box(doc: Document, part: string, w: number, h: number, x = 0, y = 0): HTMLDivElement {
  const element = doc.createElement("div");
  element.dataset.part = part;
  syncAnatomy(element);
  place(element, w, h, x, y);
  return element;
}

function place(element: HTMLElement, w: number, h: number, x: number, y: number): void {
  element.style.position = "absolute";
  element.style.left = `${x}px`;
  element.style.top = `${y}px`;
  element.style.width = `${w}px`;
  element.style.height = `${h}px`;
  element.style.transformOrigin = "0 0";
}

/**
 * A canvas showing a cached texture at `w` x `h` CSS px: a `bitmaprenderer`
 * fed a clone of the cached bitmap, so the portal shares the cache's pixels
 * instead of drawing a copy. Empty when the texture is missing.
 */
export async function textureCanvas(
  doc: Document,
  part: string,
  key: string | null,
  textures: TextureCache,
  size: { w: number; h: number; x?: number; y?: number },
): Promise<HTMLCanvasElement> {
  const canvas = doc.createElement("canvas");
  canvas.dataset.part = part;
  syncAnatomy(canvas);
  place(canvas, size.w, size.h, size.x ?? 0, size.y ?? 0);
  const clone = key === null ? null : await textures.cloneForRenderer(key);
  if (clone !== null) {
    const renderer = canvas.getContext("bitmaprenderer");
    if (renderer === null) clone.close();
    else renderer.transferFromImageBitmap(clone);
  }
  return canvas;
}

/** A name in its own language (a Turkish name keeps its dotted capitals). */
export function nameSpan(doc: Document, text: string): HTMLSpanElement {
  const span = doc.createElement("span");
  span.dataset.part = "name";
  syncAnatomy(span);
  const lang = titleTextLang(text);
  if (lang !== undefined) span.lang = lang;
  span.textContent = text;
  return span;
}

const SVG_NS = "http://www.w3.org/2000/svg";

/** lucide's `arrow-right` at 15 px. */
export function arrowGlyph(doc: Document): SVGSVGElement {
  const svg = doc.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "15");
  svg.setAttribute("height", "15");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.dataset.part = "arrow";
  syncAnatomy(svg);
  for (const d of ["M5 12h14", "m12 5 7 7-7 7"]) {
    const path = doc.createElementNS(SVG_NS, "path");
    path.setAttribute("d", d);
    svg.append(path);
  }
  return svg;
}

/** A 20 px lens (`miniLens`): the metal ring and a canvas for the place. */
export function miniLens(doc: Document, bitmap: ImageBitmap | null): HTMLSpanElement {
  const lens = doc.createElement("span");
  lens.dataset.part = "mini-lens";
  syncAnatomy(lens);
  const canvas = doc.createElement("canvas");
  if (bitmap !== null) {
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    canvas.getContext("2d")?.drawImage(bitmap, 0, 0);
  }
  lens.append(canvas);
  return lens;
}
