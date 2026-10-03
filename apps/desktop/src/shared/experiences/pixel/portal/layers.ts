// The block rebuild's layers and pictures (design-system 4.5 "Portal";
// the mockup's `buildPortal` and `.pcard`). On the main thread, only at
// Prepare: each place's picture for the worker -- a generated place's scene
// grid (one pixel per 24 px cell) or an artwork's crop at its own
// resolution, framed as the mockup frames it -- kept in the texture cache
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
import { userTextLang } from "../../../theme/userTextLang";
import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { decodeImage } from "../../../ui/art/artRaster";
import { ARTWORK_SIZE, ARTWORK_SOURCE, type ArtworkId } from "../../../ui/art/artworks";
import { derivePlace, placeKey } from "../../../ui/art/placeModel";
import { requestQuietIdle } from "../../../ui/portal/appQuiet";
import { textureKey, textures } from "../../../ui/portal/textureCache";
import { PORTAL_LAYER_ATTRIBUTE } from "../../../ui/portal/types";
import { gridPixels, spriteRects, spriteSize } from "../art/pixelArt";
import { PIXEL_ART_VERSION } from "../artVersion";
import { sceneGrid } from "../art/renderPlace";
import { landmarkSprite } from "../art/sprites";
import { METER_SEGMENTS, MOSAIC_PX } from "./curves";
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

/** How the worker reads a picture: a scene grid, an artwork's crop spanning the area, or none. */
export interface PortalPicture {
  key: string;
  mode: "grid" | "picture";
  /** CSS px of the area the picture spans from its top left corner. */
  spanW: number;
  spanH: number;
}

/**
 * The mockup's framing of the artworks over its 1440 x 816 stage (`MOSAIC.geo`):
 * the zoom over a covering fit and the picture point at the area's centre.
 */
const ARTWORK_FRAMING: Readonly<Record<ArtworkId, { zoom: number; u: number; v: number }>> = {
  tokyo: { zoom: 952 / 816, u: (720 + 12) / 1700, v: 408 / 952 },
  istanbul: { zoom: 1075 / 816, u: (720 + 469) / 1920, v: (408 + 188) / 1075 },
};

/** The source rectangle of an artwork that fills `area` as the mockup frames it. */
export function artworkCrop(id: ArtworkId, area: { w: number; h: number }): { sx: number; sy: number; sw: number; sh: number } {
  const framing = ARTWORK_FRAMING[id];
  const scale = Math.max(area.w / ARTWORK_SIZE.w, area.h / ARTWORK_SIZE.h) * framing.zoom;
  const drawnW = ARTWORK_SIZE.w * scale;
  const drawnH = ARTWORK_SIZE.h * scale;
  const left = Math.min(0, Math.max(area.w - drawnW, area.w / 2 - framing.u * drawnW));
  const top = Math.min(0, Math.max(area.h - drawnH, area.h / 2 - framing.v * drawnH));
  return { sx: -left / scale, sy: -top / scale, sw: area.w / scale, sh: area.h / scale };
}

/** The texture key of a place's portal picture for `area`. */
export function pictureKey(place: PlaceRef, area: Area, look: LookId, dpr: number): string {
  // A scene grid depends on the look, the cell count and the generator's version; a crop on the area only.
  return textureKey({
    look,
    kind: "pixel-portal",
    placeKey: place.kind === "artwork" ? placeKey(place) : `${placeKey(place)}@${PIXEL_ART_VERSION}`,
    width: Math.round(area.w),
    height: Math.round(area.h),
    dpr: place.kind === "artwork" ? 1 : dpr,
  });
}

function describe(place: PlaceRef, area: Area, key: string): PortalPicture {
  if (place.kind === "artwork") return { key, mode: "picture", spanW: area.w, spanH: area.h };
  return { key, mode: "grid", spanW: Math.ceil(area.w / MOSAIC_PX) * MOSAIC_PX, spanH: Math.ceil(area.h / MOSAIC_PX) * MOSAIC_PX };
}

/** A picture already in the texture cache, or null. */
export function readyPicture(place: PlaceRef, area: Area, look: LookId, dpr: number): PortalPicture | null {
  const key = pictureKey(place, area, look, dpr);
  return textures.has(key) ? describe(place, area, key) : null;
}

const baking = new Map<string, Promise<PortalPicture | null>>();

/**
 * Makes a place's picture for `area` and keeps it in the texture cache: a
 * generated place's scene grid (tiny), or an artwork's crop at the
 * artwork's own resolution (the worker scales it). Concurrent calls share
 * one bake; a failed decode resolves null.
 */
export function bakePicture(place: PlaceRef, area: Area, look: LookId, dpr: number): Promise<PortalPicture | null> {
  const key = pictureKey(place, area, look, dpr);
  if (textures.has(key)) return Promise.resolve(describe(place, area, key));
  const running = baking.get(key);
  if (running !== undefined) return running;
  const bake = (async () => {
    let bitmap: ImageBitmap;
    if (place.kind === "artwork") {
      const image = await decodeImage(ARTWORK_SOURCE[place.id]);
      const crop = artworkCrop(place.id, area);
      bitmap = await createImageBitmap(image, crop.sx, crop.sy, crop.sw, crop.sh);
    } else {
      const grid = sceneGrid(derivePlace(place), look, Math.ceil(area.w / MOSAIC_PX), Math.ceil(area.h / MOSAIC_PX));
      bitmap = await createImageBitmap(new ImageData(gridPixels(grid), grid.w, grid.h));
    }
    textures.put(key, bitmap);
    return describe(place, area, key);
  })()
    .catch(() => null)
    .finally(() => baking.delete(key));
  baking.set(key, bake);
  return bake;
}

/**
 * Makes the pictures of `places` for the area under a `chromeH` px bar in a
 * `width` x `height` window, one per idle callback, so a portal's Prepare
 * finds them made (the artworks' decode is the slow part). Returns a cancel.
 */
export function warmPictures(places: readonly PlaceRef[], chromeH: number, size: { width: number; height: number }, look: LookId, dpr: number): () => void {
  const area: Area = { x: 0, y: chromeH, w: size.width, h: Math.max(1, size.height - chromeH) };
  const queue = [...places];
  let cancelIdle: () => void = () => undefined;
  let cancelled = false;
  // Each picture waits for idle time in a quiet app (no portal, no switch).
  const next = () => {
    const place = queue.shift();
    if (place === undefined) return;
    void bakePicture(place, area, look, dpr).finally(() => {
      if (!cancelled) cancelIdle = requestQuietIdle(next);
    });
  };
  cancelIdle = requestQuietIdle(next);
  return () => {
    cancelled = true;
    cancelIdle();
  };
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

/** The canvas the worker draws on, over the covered area, one pixel per device pixel. */
export function canvasLayer(ctx: PortalContext, area: Area): HTMLCanvasElement {
  const canvas = ctx.root.ownerDocument.createElement("canvas");
  canvas.width = Math.max(1, Math.round(area.w * ctx.viewport.dpr));
  canvas.height = Math.max(1, Math.round(area.h * ctx.viewport.dpr));
  canvas.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
  canvas.setAttribute("aria-hidden", "true");
  canvas.dataset.scope = "pixel-portal";
  canvas.dataset.part = "canvas";
  syncAnatomy(canvas);
  Object.assign(canvas.style, { left: `${area.x}px`, top: `${area.y}px`, width: `${area.w}px`, height: `${area.h}px` });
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
  const fromLang = userTextLang(text.from);
  if (fromLang !== undefined) from.lang = fromLang;
  const entering = layer(doc, "span", "entering");
  entering.textContent = text.entering;
  kicker.append(from, icon(doc, ARROW), entering);
  const title = layer(doc, "div", "title");
  const plate = layer(doc, "span", "sprite");
  const sprite = landmarkSprite(derivePlace(to));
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
  const nameLang = userTextLang(text.to);
  if (nameLang !== undefined) name.lang = nameLang;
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
