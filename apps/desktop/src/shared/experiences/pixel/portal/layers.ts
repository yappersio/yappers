// The block rebuild's layers and pictures (design-system 4.5 "Portal";
// the mockup's `buildPortal` and `.pcard`). On the main thread, only at
// Prepare: each place's picture for the worker -- an artwork's crop at its
// own resolution, framed as the mockup frames it -- kept in the texture cache
// (so a hover's preparation serves the click) and handed to the worker as
// clones; the covered area (everything under the skyline bar); the canvas
// layer; and the travel card with its three dithered copies (the mockup's
// `d25`, `d50`, `d75` steps are copies under static masks whose opacity
// steps) and its 16-segment meter (one fill layer stepping one segment
// pitch, a sixteenth of its own width, at a time under the meter's
// clip). Raw colours and durations are
// allowed under `portal/**` (plan 6.6); the card's colours are the skin's.

import type { PortalContext } from "../../../theme/themePack";
import type { LookId } from "../../../theme/experiences";
import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { catalogBitmap } from "../../../ui/art/catalogImages";
import { SOFTEN_CSS_PX } from "../../../ui/art/catalogModel";
import { placeKey } from "../../../ui/art/placeModel";
import { textureKey, textures } from "../../../ui/portal/textureCache";
import { PORTAL_LAYER_ATTRIBUTE } from "../../../ui/portal/types";
import { spriteRects, spriteSize } from "../art/pixelArt";
import { landmarkSprite } from "../art/sprites";
import { METER_SEGMENTS } from "./curves";
import { syncAnatomy } from "../../../ui/anatomy";

/** The covered area in zoomed CSS px. */
export interface Area {
  x: number;
  y: number;
  w: number;
  h: number;
}

function rootZoom(doc: Document): number {
  const zoom = Number.parseFloat(doc.documentElement.style.zoom);
  return Number.isFinite(zoom) && zoom > 0 ? zoom : 1;
}

/** Everything under the skyline bar (or the pre-product window strip), in zoomed CSS px. */
export function coveredArea(ctx: PortalContext): Area {
  const doc = ctx.root.ownerDocument;
  const chrome = ctx.regions.chrome;
  const strip = chrome.matches('[data-region="banner"], [data-part="window-strip"]')
    ? chrome
    : doc.querySelector<HTMLElement>('[data-scope="shell"]:is([data-part="titlebar"], [data-part="window-strip"])');
  const zoom = rootZoom(doc);
  const top = strip === null ? 0 : strip.getBoundingClientRect().bottom / zoom;
  return { x: 0, y: top, w: ctx.viewport.w, h: Math.max(1, ctx.viewport.h - top) };
}

// ---------------------------------------------------------------------------
// Pictures.

/** An artwork's crop spanning the area, as the worker reads it. */
export interface PortalPicture {
  key: string;
  /** CSS px of the area the picture spans from its top left corner. */
  spanW: number;
  spanH: number;
}

/** The texture key of a place's portal picture for `area`; a crop depends on the area only. */
export function pictureKey(place: PlaceRef, area: Area, look: LookId): string {
  return textureKey({ look, kind: "pixel-portal", placeKey: placeKey(place), width: Math.round(area.w), height: Math.round(area.h), dpr: 1 });
}

function describe(area: Area, key: string): PortalPicture {
  return { key, spanW: area.w, spanH: area.h };
}

/** A picture already in the texture cache, or null. */
export function readyPicture(place: PlaceRef, area: Area, look: LookId): PortalPicture | null {
  const key = pictureKey(place, area, look);
  return textures.has(key) ? describe(area, key) : null;
}

const baking = new Map<string, Promise<PortalPicture | null>>();

/**
 * Makes a place's picture for `area` (an artwork's crop at the artwork's
 * own resolution, softened by `SOFTEN_CSS_PX` for the sets that soften; the
 * worker scales it) and keeps it in the texture cache. Concurrent calls
 * share one bake; a failed decode resolves null.
 */
export function bakePicture(place: PlaceRef, area: Area, look: LookId): Promise<PortalPicture | null> {
  const key = pictureKey(place, area, look);
  if (textures.has(key)) return Promise.resolve(describe(area, key));
  const running = baking.get(key);
  if (running !== undefined) return running;
  const bake = (async () => {
    // The area is in CSS px and the bitmap has one pixel per CSS px.
    textures.put(key, await catalogBitmap(place.id, Math.round(area.w), Math.round(area.h), SOFTEN_CSS_PX));
    return describe(area, key);
  })()
    .catch(() => null)
    .finally(() => baking.delete(key));
  baking.set(key, bake);
  return bake;
}

// ---------------------------------------------------------------------------
// DOM layers.

function layer(doc: Document, tag: string, part: string): HTMLElement {
  const element = doc.createElement(tag);
  element.dataset.scope = "pixel-portal";
  element.dataset.part = part;
  syncAnatomy(element);
  return element;
}

/**
 * The canvas the worker draws on, over the covered area: one pixel per CSS pixel, scaled up to the
 * screen's pixels without smoothing. Every block, cell, dot and bevel lies on whole CSS pixels, so
 * the mosaic shows as drawn at any density, at a fraction of the pixels a frame fills.
 */
export function canvasLayer(ctx: PortalContext, area: Area): HTMLCanvasElement {
  const canvas = ctx.root.ownerDocument.createElement("canvas");
  canvas.width = Math.max(1, Math.round(area.w));
  canvas.height = Math.max(1, Math.round(area.h));
  canvas.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
  canvas.setAttribute("aria-hidden", "true");
  canvas.dataset.scope = "pixel-portal";
  canvas.dataset.part = "canvas";
  syncAnatomy(canvas);
  Object.assign(canvas.style, { left: `${area.x}px`, top: `${area.y}px`, width: `${area.w}px`, height: `${area.h}px`,
    imageRendering: "pixelated" });
  ctx.root.append(canvas);
  return canvas;
}

const SVG = "http://www.w3.org/2000/svg";

function icon(doc: Document, paths: readonly string[]): SVGSVGElement {
  const svg = doc.createElementNS(SVG, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  svg.dataset.scope = "pixel-portal";
  svg.dataset.part = "icon";
  syncAnatomy(svg);
  for (const d of paths) {
    const path = doc.createElementNS(SVG, "path");
    path.setAttribute("d", d);
    svg.append(path);
  }
  return svg;
}

/** lucide's arrow-right and refresh-cw (ISC), as the mockup draws them. */
const ARROW = ["M5 12h14", "m12 5 7 7-7 7"];
const REFRESH = ["M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8", "M21 3v5h-5", "M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16", "M8 16H3v5"];

export interface CardText {
  from: string;
  to: string;
  entering: string;
  /** The destination's facts the backend reported ("5 channels", "23 members"), or none. */
  facts: readonly string[];
}

export interface CardLayers {
  /** The card, and its copies under the 25, 50 and 75 % dither masks. */
  card: HTMLElement;
  copies: Record<25 | 50 | 75, HTMLElement>;
  /** The full card's meter fill, and each copy's full meter. */
  fill: HTMLElement;
  fullFills: HTMLElement[];
  remove(): void;
}

function cardElement(doc: Document, text: CardText, to: PlaceRef, area: Area): { card: HTMLElement; fill: HTMLElement } {
  const card = layer(doc, "div", "card");
  card.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
  card.setAttribute("aria-hidden", "true");
  Object.assign(card.style, { left: `${area.x + 40}px`, top: `${area.y + 40}px` });
  const kicker = layer(doc, "p", "kicker");
  const from = layer(doc, "span", "from");
  from.textContent = text.from;
  from.dataset.userText = "";
  const entering = layer(doc, "span", "entering");
  entering.textContent = text.entering;
  kicker.append(from, icon(doc, ARROW), entering);
  const title = layer(doc, "div", "title");
  const plate = layer(doc, "span", "sprite");
  const sprite = landmarkSprite(to);
  const size = spriteSize(sprite);
  const svg = doc.createElementNS(SVG, "svg");
  svg.setAttribute("viewBox", `0 0 ${size.w} ${size.h}`);
  svg.setAttribute("shape-rendering", "crispEdges");
  svg.style.setProperty("--_cells-w", String(size.w));
  svg.style.setProperty("--_cells-h", String(size.h));
  // Generated markup of the sprite's own cells (no text from outside).
  svg.innerHTML = spriteRects(sprite);
  plate.append(svg);
  const name = layer(doc, "h3", "name");
  name.textContent = text.to;
  name.dataset.userText = "";
  title.append(plate, name);
  const meter = layer(doc, "div", "meter");
  for (let segment = 0; segment < METER_SEGMENTS; segment += 1) meter.append(layer(doc, "i", "segment"));
  const fill = layer(doc, "i", "fill");
  meter.append(fill);
  card.append(kicker, title, meter);
  if (text.facts.length > 0) {
    const facts = layer(doc, "p", "facts");
    const first = layer(doc, "span", "fact");
    first.textContent = text.facts[0];
    facts.append(icon(doc, REFRESH), first);
    for (const fact of text.facts.slice(1)) {
      const more = layer(doc, "span", "fact-mono");
      more.textContent = fact;
      facts.append(more);
    }
    card.append(facts);
  }
  return { card, fill };
}

/**
 * The meter fill's pose with `segments` of 16 showing. The fill is one pixel
 * unit wider than the meter (a segment and its gap, 16 times), so a sixteenth
 * of its own width is one segment's pitch at every scale.
 */
export function meterFill(segments: number): string {
  return `translateX(${((segments - METER_SEGMENTS) * 100) / METER_SEGMENTS}%)`;
}

/** The travel card and its dithered copies, hidden until Commit, over the covered area. */
export function cardLayers(ctx: PortalContext, area: Area, text: CardText, to: PlaceRef): CardLayers {
  const doc = ctx.root.ownerDocument;
  const { card, fill } = cardElement(doc, text, to, area);
  fill.style.transform = meterFill(0);
  const copies = {} as Record<25 | 50 | 75, HTMLElement>;
  const fullFills: HTMLElement[] = [];
  for (const mask of [25, 50, 75] as const) {
    const copy = card.cloneNode(true) as HTMLElement;
    copy.dataset.mask = String(mask);
    copy.style.opacity = "0";
    const copyFill = copy.querySelector<HTMLElement>('[data-part="fill"]');
    if (copyFill !== null) {
      copyFill.style.transform = "none";
      copyFill.style.opacity = "0";
      fullFills.push(copyFill);
    }
    copies[mask] = copy;
  }
  card.style.opacity = "0";
  ctx.root.append(card, copies[25], copies[50], copies[75]);
  return {
    card,
    copies,
    fill,
    fullFills,
    remove() {
      card.remove();
      for (const copy of Object.values(copies)) copy.remove();
    },
  };
}
