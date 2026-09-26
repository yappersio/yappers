// The relay jump's layers (design-system 4.6 "Portal", 5.3.3; the mockup's
// `#portal`): built hidden during Prepare in the portal root, styled inline
// (raw values are allowed under `portal/**`, plan 6.6), each top-level layer
// marked `data-portal-layer` so the engine shows and promotes it at Commit.
//
// The mockup drives its wipes with one animated custom property (`--bx`) on
// clip-path polygons; here every wipe is a sliding window (T5): an
// `overflow: hidden` box skewed like the band and translated to the band's
// position, its content counter-transformed with the same keyframes, so only
// transform animates. The band, its hairline, the lime edge and the tape ride
// in one group. Pictures are canvases drawn once at Prepare from the place's
// world in the texture cache, framed like the concept (cover, 60 % / 36 %):
// the colour canvases at most 1x, the duotones (grey graded with a 2D filter,
// multiplied onto orange or lime, with the halftone dots) at most 0.5x, as
// sprites of their glitch-slice poses (one stepping layer instead of one per
// slice); the scanlines and a grain tile baked in the effects worker share
// one 1x canvas, the vignette a small one. Words come from the catalog as DOM text
// (the tape, the HUD), each user-typed name in its own language.

import { enCatalog } from "../../../../i18n/catalogs/en";
import { trCatalog } from "../../../../i18n/catalogs/tr";
import type { MessageCatalog } from "../../../../i18n/types";
import type { PortalContext } from "../../../theme/themePack";
import { userTextLang } from "../../../theme/userTextLang";
import { effects } from "../../../ui/portal/effectsClient";
import { textures } from "../../../ui/portal/textureCache";
import { PORTAL_LAYER_ATTRIBUTE } from "../../../ui/portal/types";
import { aroundName } from "../catalogParts";
import { barcodeBars } from "../decor/Texture";
import { BAND_LAG, BAND_SKEW_DEG, BAND_SLANT, BAND_W, HC_REF, WC_REF } from "./curves";

export const LIME = "#d4ff00";
export const ORANGE = "#ff5a1f";
const INK = "#050604";
const SCRIM = "#040503";
/** The dim stand-ins of a world that has not arrived yet (5.3.2): never a flat accent. */
const DIM_ORANGE = "#2a1409";
const DIM_LIME = "#1a1f08";
const PANEL = "rgba(5, 6, 4, 0.9)";
const PAPER = "#f2f4ec";
const TEXT_1 = "#edf0e6";
const TEXT_2 = "#a7ad9d";
const TEXT_3 = "#878e81";
const LINE_1 = "rgba(233, 240, 220, 0.075)";
const SCANLINE = "rgba(0, 0, 0, 0.32)";
const HALFTONE_DOT = "rgba(0, 0, 0, 0.275)";
const VIGNETTE_EDGE = "rgba(0, 0, 0, 0.45)";
const VIGNETTE_CLEAR = "rgba(0, 0, 0, 0)";
const EDGE =
  "linear-gradient(90deg, rgba(212, 255, 0, 0), rgba(212, 255, 0, 0.22) 44%, #d4ff00 48.5%, #f4ffb8 50%, #d4ff00 51.5%, rgba(212, 255, 0, 0.22) 56%, rgba(212, 255, 0, 0))";
export const BAND = "repeating-linear-gradient(135deg, #d4ff00 0 17px, #070806 17px 34px)";
const BAND_EDGE = "inset 5px 0 0 #050604, inset -5px 0 0 #050604";
const ROUTE = "linear-gradient(90deg, #ff5a1f, #d4ff00)";
const PACKET = "#ffffff";
const PACKET_GLOW = "0 0 12px #ffffff";

const FONT_DISPLAY = "var(--hub-font-display)";
const FONT_MONO = "var(--hub-font-mono)";
const FONT_UI = "var(--hub-font-ui)";

/** Canvas scales: the colour pictures at most 1x, the duotones and slices at most 0.5x. */
const COLOUR_SCALE = 1;
const DUOTONE_SCALE = 0.5;
/** The concept's framing of a place (`background-position: 60% 36%`, cover). */
const FOCUS = { x: 0.6, y: 0.36 } as const;
/** The halftone's period and the grain tile's opacity (the mockup's 4 px dots and grain). */
const HALFTONE_PX = 4;
const GRAIN_OPACITY = 0.08;
/** The grain tile's side, baked once in the effects worker and repeated. */
const GRAIN_TILE_PX = 180;
/** The dotted leaders of the HUD log rows. */
const LEADERS = " ..................";

/** The words of the pack in the document's language (the portal runs outside React). */
function relayText(doc: Document): MessageCatalog["experienceRelay"] {
  return doc.documentElement.lang.toLowerCase().startsWith("tr") ? trCatalog.experienceRelay : enCatalog.experienceRelay;
}

// ---------------------------------------------------------------------------
// Geometry.

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** Where a jump plays: the covered area, its scale against the reference, the place card inside it. */
export interface JumpGeometry {
  /** The covered area in zoomed CSS px: right of the door column, below the title bar. */
  area: Box;
  /** Horizontal and vertical scale against the reference area (1344 x 860). */
  kx: number;
  ky: number;
  /** The place card, relative to the area. */
  card: Box;
  /** How far the nav footer's mirror (5.3.9) reaches up from the area's bottom over its start side. */
  footerLift: number;
  dpr: number;
}

/** The place card's box when none is on screen (the nav column's top, 264 x 156). */
const CARD_FALLBACK = { w: 264, h: 156 } as const;

/** The root zoom of design-system 8.8: measured rectangles are divided by it. */
function rootZoom(doc: Document): number {
  const zoom = Number.parseFloat(doc.documentElement.style.zoom);
  return Number.isFinite(zoom) && zoom > 0 ? zoom : 1;
}

/** A measured rectangle in zoomed CSS px. */
export function zoomedRect(element: Element): DOMRect {
  const zoom = rootZoom(element.ownerDocument);
  const box = element.getBoundingClientRect();
  return new DOMRect(box.x / zoom, box.y / zoom, box.width / zoom, box.height / zoom);
}

/** The bottom of the strip above the covered area: the title bar, or the pre-product window strip. */
function stripBottom(ctx: PortalContext): number {
  const doc = ctx.root.ownerDocument;
  const chrome = ctx.regions.chrome;
  const strip = chrome.matches('[data-region="banner"], [data-part="window-strip"]')
    ? chrome
    : doc.querySelector<HTMLElement>('[data-scope="shell"]:is([data-part="titlebar"], [data-part="window-strip"])');
  if (strip !== null) return zoomedRect(strip).bottom;
  return Number.parseFloat(getComputedStyle(doc.documentElement).getPropertyValue("--hub-layout-chrome-h")) || 0;
}

export function jumpGeometry(ctx: PortalContext, card: DOMRect | null, footer: DOMRect | null): JumpGeometry {
  const nav = ctx.regions.nav.rect;
  const x = nav.width > 0 ? Math.max(0, nav.x) : 0;
  const y = Math.max(0, Math.min(ctx.viewport.h - 1, stripBottom(ctx)));
  const area = { x, y, w: Math.max(1, ctx.viewport.w - x), h: Math.max(1, ctx.viewport.h - y) };
  const source = card ?? new DOMRect(x, y, CARD_FALLBACK.w, CARD_FALLBACK.h);
  const footerLift =
    footer !== null && footer.width > 0 && footer.x < area.x + area.w / 2 && footer.bottom > area.y
      ? Math.max(0, area.y + area.h - footer.y)
      : 0;
  return {
    area,
    kx: area.w / WC_REF,
    ky: area.h / HC_REF,
    card: { x: source.x - area.x, y: source.y - area.y, w: source.width, h: source.height },
    footerLift,
    dpr: ctx.viewport.dpr,
  };
}

/** The band's measures in this geometry. */
export function bandMeasures(geometry: JumpGeometry): { bw: number; lag: number; slant: number } {
  return { bw: BAND_W * geometry.kx, lag: BAND_LAG * geometry.kx, slant: BAND_SLANT * geometry.ky };
}

// ---------------------------------------------------------------------------
// Textures: each place's world bitmap, from the texture cache.

/** A world's texture key when its bitmap is resident now, else null (the quick variant never waits). */
export function readyWorld(worldKey: string): string | null {
  return textures.has(worldKey) ? worldKey : null;
}

let grain: Promise<ImageBitmap | null> | null = null;

/**
 * Turns the grey noise into black grain whose alpha is the noise's darkness
 * (the mockup's grain darkens, never greys), with one SVG colour-matrix
 * filter pass over the small tile.
 */
async function blackGrain(noise: ImageBitmap): Promise<ImageBitmap | null> {
  const doc = document;
  const svg = doc.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("width", "0");
  svg.setAttribute("height", "0");
  svg.setAttribute("aria-hidden", "true");
  svg.style.position = "absolute";
  const filter = doc.createElementNS("http://www.w3.org/2000/svg", "filter");
  filter.id = "relay-grain-alpha";
  filter.setAttribute("color-interpolation-filters", "sRGB");
  const matrix = doc.createElementNS("http://www.w3.org/2000/svg", "feColorMatrix");
  matrix.setAttribute("type", "matrix");
  matrix.setAttribute("values", "0 0 0 0 0  0 0 0 0 0  0 0 0 0 0  -1 0 0 0 1");
  filter.append(matrix);
  svg.append(filter);
  doc.body.append(svg);
  try {
    const canvas = doc.createElement("canvas");
    canvas.width = noise.width;
    canvas.height = noise.height;
    const context = canvas.getContext("2d");
    if (context === null) return null;
    context.filter = `url(#${filter.id})`;
    context.drawImage(noise, 0, 0);
    return await createImageBitmap(canvas);
  } finally {
    svg.remove();
    noise.close();
  }
}

/** The grain tile, baked once in the effects worker (null when the bake fails: no grain). */
export function grainTile(): Promise<ImageBitmap | null> {
  grain ??= effects
    .bake({ kind: "noise", width: GRAIN_TILE_PX, height: GRAIN_TILE_PX, seed: "relay-grain", alpha: 1, mono: true }, [])
    .then(blackGrain)
    .catch(() => null);
  return grain;
}

/** Keeps the worlds of a jump through eviction until the returned function runs. */
export function pinTextures(keys: ReadonlyArray<string | null>): () => void {
  const releases = keys.filter((key): key is string => key !== null).map((key) => textures.pin(key));
  return () => releases.forEach((release) => release());
}

// ---------------------------------------------------------------------------
// DOM helpers.

type Style = Partial<Record<string, string>>;

export function el(doc: Document, tag: string, style: Style, part?: string): HTMLElement {
  const element = doc.createElement(tag);
  for (const [name, value] of Object.entries(style)) {
    if (value !== undefined) element.style.setProperty(name.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`), value);
  }
  if (part !== undefined) {
    element.dataset.scope = "relay-portal";
    element.dataset.part = part;
  }
  return element;
}

function layer(element: HTMLElement): HTMLElement {
  element.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
  element.style.visibility = "hidden";
  return element;
}

/** A text span in the language of the text itself (3.6). */
function userText(doc: Document, text: string): HTMLElement {
  const span = doc.createElement("span");
  span.lang = userTextLang(text);
  span.textContent = text;
  return span;
}

const FILL: Style = { position: "absolute", inset: "0" };

/** A canvas covering `box` (area px) at `scale` canvas px per CSS px. */
function boxCanvas(doc: Document, box: Box, scale: number): HTMLCanvasElement {
  const canvas = doc.createElement("canvas");
  canvas.width = Math.max(1, Math.round(box.w * scale));
  canvas.height = Math.max(1, Math.round(box.h * scale));
  Object.assign(canvas.style, { position: "absolute", left: `${box.x}px`, top: `${box.y}px`, width: `${box.w}px`, height: `${box.h}px` });
  return canvas;
}

/** The mockup's duotone grade (`.pt-duo .gray`): grey scale, contrast 1.6, brightness 1.12. */
const DUOTONE_GRADE = "grayscale(1) contrast(1.6) brightness(1.12)";

interface Tone {
  colour: string;
  invert: boolean;
}

/**
 * Draws the world `key` into `canvas`, which shows `box` of the area: the
 * world covers the whole area framed at the concept's 60 % / 36 %; with a
 * tone, the graded grey is multiplied onto it (inverted first for an
 * inverted slice) and the halftone dots laid over. A missing world paints
 * the dim stand-in.
 */
function paintWorld(canvas: HTMLCanvasElement, geometry: JumpGeometry, box: Box, key: string | null, fallback: string, tone: Tone | undefined): void {
  const context = canvas.getContext("2d");
  if (context === null) return;
  const bitmap = key === null ? null : textures.get(key);
  if (bitmap === null) {
    context.fillStyle = fallback;
    context.fillRect(0, 0, canvas.width, canvas.height);
    return;
  }
  const scale = canvas.width / box.w;
  const { w, h } = geometry.area;
  const cover = Math.max(w / bitmap.width, h / bitmap.height);
  const drawW = bitmap.width * cover;
  const drawH = bitmap.height * cover;
  const rect = {
    x: ((w - drawW) * FOCUS.x - box.x) * scale,
    y: ((h - drawH) * FOCUS.y - box.y) * scale,
    w: drawW * scale,
    h: drawH * scale,
  };
  if (tone === undefined) {
    textures.draw(key as string, context, rect);
    return;
  }
  context.fillStyle = tone.colour;
  context.fillRect(0, 0, canvas.width, canvas.height);
  context.globalCompositeOperation = "multiply";
  context.filter = tone.invert ? `${DUOTONE_GRADE} invert(1)` : DUOTONE_GRADE;
  textures.draw(key as string, context, rect);
  context.filter = "none";
  // The halftone (the mockup's `.pt-halftone`): dark dots every 4 px, multiplied.
  const pattern = halftonePattern(context, HALFTONE_PX * scale);
  if (pattern !== null) {
    context.fillStyle = pattern;
    context.fillRect(0, 0, canvas.width, canvas.height);
  }
  context.globalCompositeOperation = "source-over";
}

/** A repeating dot of the halftone, one tile per period (a period under 2 px shows none). */
function halftonePattern(context: CanvasRenderingContext2D, period: number): CanvasPattern | null {
  const size = Math.round(period);
  if (size < 2) return null;
  const tile = context.canvas.ownerDocument.createElement("canvas");
  tile.width = size;
  tile.height = size;
  const dot = tile.getContext("2d");
  if (dot === null) return null;
  dot.fillStyle = HALFTONE_DOT;
  dot.beginPath();
  // The mockup's `radial-gradient(dot 34%, transparent 36%) 0 0 / 4px 4px`: a radius of 0.24 periods.
  dot.arc(size / 2, size / 2, size * 0.24, 0, Math.PI * 2);
  dot.fill();
  return context.createPattern(tile, "repeat");
}

/** Redraws a place's canvases once its world has arrived (a late bake). */
type Painters = Array<(key: string) => void>;

/** The place in full colour over the whole area (at most 1x), painted now and again when a late world lands. */
function colourCanvas(doc: Document, geometry: JumpGeometry, key: string | null, fallback: string, painters: Painters): HTMLCanvasElement {
  const box = { x: 0, y: 0, w: geometry.area.w, h: geometry.area.h };
  const canvas = boxCanvas(doc, box, Math.min(geometry.dpr, COLOUR_SCALE));
  paintWorld(canvas, geometry, box, key, fallback, undefined);
  if (key === null) painters.push((late) => paintWorld(canvas, geometry, box, late, fallback, undefined));
  return canvas;
}

/** A glitch slice: a strip at `t`/`h` % of the height, shifted by `a`, `b` or `c` reference px per pose. */
interface Slice {
  t: number;
  h: number;
  a: number;
  b: number;
  c: number;
  invert: boolean;
}

/** The poses of the glitch slices (`pt-slice`): in place, then shifted by `a`, `b` or `c`. */
export const SLICE_POSES = ["0", "a", "b", "c"] as const;

/** Draws the duotone with its slices in every pose, one pose per frame of the sprite, top to bottom. */
function paintSprite(
  canvas: HTMLCanvasElement,
  geometry: JumpGeometry,
  key: string | null,
  colour: string,
  fallback: string,
  slices: readonly Slice[],
): void {
  const context = canvas.getContext("2d");
  if (context === null) return;
  const doc = canvas.ownerDocument;
  const whole = { x: 0, y: 0, w: geometry.area.w, h: geometry.area.h };
  const frame = (invert: boolean) => {
    const surface = doc.createElement("canvas");
    surface.width = canvas.width;
    surface.height = Math.round(canvas.height / SLICE_POSES.length);
    paintWorld(surface, geometry, whole, key, fallback, { colour, invert });
    return surface;
  };
  const base = frame(false);
  const inverted = slices.some((slice) => slice.invert) ? frame(true) : base;
  const scale = canvas.width / geometry.area.w;
  const height = base.height;
  SLICE_POSES.forEach((pose, row) => {
    const top = row * height;
    context.drawImage(base, 0, top);
    for (const slice of slices) {
      const y = Math.round((slice.t / 100) * height);
      const h = Math.max(1, Math.round((slice.h / 100) * height));
      const dx = (pose === "0" ? 0 : slice[pose]) * geometry.kx * scale;
      context.drawImage(slice.invert ? inverted : base, 0, y, base.width, h, dx, top + y, base.width, h);
    }
  });
}

/**
 * The duotone as a sprite of its slice poses (0.5x): the slices then step
 * by moving one canvas (`translateY` of a pose's height) instead of one
 * layer per slice. Without slices it is the plain duotone.
 */
function duoSprite(
  doc: Document,
  geometry: JumpGeometry,
  key: string | null,
  colour: string,
  fallback: string,
  slices: readonly Slice[],
  painters: Painters,
): HTMLCanvasElement {
  const frames = slices.length === 0 ? 1 : SLICE_POSES.length;
  const scale = Math.min(geometry.dpr, DUOTONE_SCALE);
  const { w, h } = geometry.area;
  const canvas = boxCanvas(doc, { x: 0, y: 0, w, h: h * frames }, scale);
  canvas.height = Math.max(1, Math.round(h * scale)) * frames;
  const paint = (world: string | null) => {
    if (frames === 1) paintWorld(canvas, geometry, { x: 0, y: 0, w, h }, world, fallback, { colour, invert: false });
    else paintSprite(canvas, geometry, world, colour, fallback, slices);
  };
  paint(key);
  if (key === null) painters.push(paint);
  return canvas;
}

/** The scanlines and the grain over the unresolved part, in one 1x canvas. */
function scanCanvas(doc: Document, geometry: JumpGeometry, grain: ImageBitmap | null): HTMLCanvasElement {
  const box = { x: 0, y: 0, w: geometry.area.w, h: geometry.area.h };
  const canvas = boxCanvas(doc, box, Math.min(geometry.dpr, COLOUR_SCALE));
  const context = canvas.getContext("2d");
  if (context === null) return canvas;
  const scale = canvas.width / box.w;
  context.fillStyle = SCANLINE;
  for (let y = 0; y < canvas.height; y += 3 * scale) context.fillRect(0, y, canvas.width, Math.max(1, scale));
  if (grain !== null) {
    const pattern = context.createPattern(grain, "repeat");
    if (pattern !== null) {
      context.globalAlpha = GRAIN_OPACITY;
      context.fillStyle = pattern;
      context.fillRect(0, 0, canvas.width, canvas.height);
      context.globalAlpha = 1;
    }
  }
  return canvas;
}

/** The vignette, baked small and scaled up (a full-area gradient never becomes a live layer). */
function vignetteCanvas(doc: Document, geometry: JumpGeometry): HTMLCanvasElement {
  const small = { w: 336, h: Math.max(1, Math.round((336 * geometry.area.h) / geometry.area.w)) };
  const canvas = doc.createElement("canvas");
  canvas.width = small.w;
  canvas.height = small.h;
  Object.assign(canvas.style, { position: "absolute", inset: "0", width: "100%", height: "100%" });
  const context = canvas.getContext("2d");
  if (context === null) return canvas;
  // `radial-gradient(ellipse at 50% 50%, clear 55%, edge)`: an ellipse reaching the corners.
  context.save();
  context.translate(small.w / 2, small.h / 2);
  context.scale(small.w / Math.SQRT2, small.h / Math.SQRT2);
  const gradient = context.createRadialGradient(0, 0, 0, 0, 0, 1);
  gradient.addColorStop(0.55, VIGNETTE_CLEAR);
  gradient.addColorStop(1, VIGNETTE_EDGE);
  context.fillStyle = gradient;
  context.fillRect(-1, -1, 2, 2);
  context.restore();
  return canvas;
}

// ---------------------------------------------------------------------------
// Sliding windows (T5).

/** A skewed window and its counter-transformed content. */
export interface SlidingWindow {
  window: HTMLElement;
  content: HTMLElement;
  /** Which side of its edge the window shows. */
  side: "left" | "right";
  /** The window's keyframe at edge position `e` (area px, at the vertical centre). */
  outer(e: number): string;
  /** The content's matching counter keyframe. */
  inner(e: number): string;
}

/** The keyframe writers of a sliding window (the window's and the content's). */
export function windowTransforms(): Pick<SlidingWindow, "outer" | "inner"> {
  const skew = `skewX(${BAND_SKEW_DEG}deg)`;
  const unskew = `skewX(${-BAND_SKEW_DEG}deg)`;
  return {
    outer: (e) => `translateX(${e}px) ${skew}`,
    inner: (e) => `${unskew} translateX(${-e}px)`,
  };
}

function slidingWindow(doc: Document, geometry: JumpGeometry, side: "left" | "right", part: string): SlidingWindow {
  const { w, h } = geometry.area;
  const window = el(
    doc,
    "div",
    {
      position: "absolute",
      top: "0",
      left: side === "left" ? `${-2 * w}px` : "0",
      width: `${2 * w}px`,
      height: `${h}px`,
      overflow: "hidden",
      transformOrigin: side === "left" ? "100% 50%" : "0 50%",
    },
    part,
  );
  const content = el(doc, "div", {
    position: "absolute",
    top: "0",
    left: side === "left" ? `${2 * w}px` : "0",
    width: `${w}px`,
    height: `${h}px`,
    transformOrigin: "0 50%",
  });
  window.append(content);
  return { window, content, side, ...windowTransforms() };
}

/**
 * A clip whose bottom edge moves (a `translateY` window, the place card's
 * edge): translating `outer` up by c and `inner` down by c hides the bottom
 * c px of the content in place.
 */
function bottomClip(doc: Document): { outer: HTMLElement; inner: HTMLElement } {
  const outer = el(doc, "div", { ...FILL, overflow: "hidden" });
  const inner = el(doc, "div", { ...FILL });
  outer.append(inner);
  return { outer, inner };
}

// ---------------------------------------------------------------------------
// The whole jump.

export interface JumpText {
  fromCode: string;
  toCode: string;
  fromLabel: string;
  toLabel: string;
  fromIndex: string | null;
  toIndex: string | null;
  toMembers: number | null;
  /** The jump lands in a Space, whose channels are end-to-end encrypted: the log and the tape say "E2EE". */
  encrypted: boolean;
}

export interface JumpLayers {
  stage: HTMLElement;
  scrim: HTMLElement;
  vignette: HTMLElement;
  src: SlidingWindow;
  depart: HTMLElement;
  departClip: { outer: HTMLElement; inner: HTMLElement };
  /** The orange duotone over the departing colour (it hard-cuts in). */
  srcDuo: HTMLElement;
  /** The orange duotone's slice poses (`SLICE_POSES`), stepped by `translateY`. */
  srcSprite: HTMLCanvasElement;
  fromHud: HTMLElement;
  dduo: SlidingWindow;
  dduoZoom: HTMLElement;
  dstSprite: HTMLCanvasElement;
  dcol: SlidingWindow;
  dcolZoom: HTMLElement;
  dcolClip: { outer: HTMLElement; inner: HTMLElement };
  /** The band, its orange hairline, the lime scan edge and the tape, moving as one. */
  bandGroup: HTMLElement;
  blocks: HTMLElement[];
  slashes: HTMLElement[];
  scan: SlidingWindow;
  toHud: HTMLElement;
  hud: HTMLElement;
  packet: HTMLElement;
  logLines: Array<{ outer: HTMLElement; inner: HTMLElement }>;
  prog: HTMLElement;
  fill: { outer: HTMLElement; inner: HTMLElement };
  /** Redraws the departing (`source`) or arriving place once a late world bake lands. */
  paintLate(side: "source" | "destination", key: string): void;
}

interface JumpLayerOptions {
  /** The quick variant: no HUD, tape, blocks, slashes, slices or scanlines. */
  quick: boolean;
  srcSlices: readonly Slice[];
  dstSlices: readonly Slice[];
  blocks: ReadonlyArray<{ x: number; y: number; w: number; h: number; tone: "lime" | "orange" | "paper" }>;
  slashes: ReadonlyArray<{ y: number; w: number; h: number }>;
  /** The baked grain tile, when it is ready. */
  grain: ImageBitmap | null;
}

function micro(size = 9.5): Style {
  return {
    font: `500 ${size}px/1 ${FONT_MONO}`,
    letterSpacing: "0.12em",
    textTransform: "uppercase",
    fontVariantLigatures: "none",
  };
}

/** A label with lime `//` separators. */
function slashed(doc: Document, pieces: readonly (string | HTMLElement)[], style: Style): HTMLElement {
  const label = el(doc, "div", style);
  pieces.forEach((piece, index) => {
    if (index > 0) {
      const slash = el(doc, "span", { color: LIME });
      slash.textContent = " // ";
      label.append(slash);
    }
    label.append(typeof piece === "string" ? doc.createTextNode(piece) : piece);
  });
  return label;
}

function codeBlock(
  doc: Document,
  part: "from" | "to",
  label: readonly (string | HTMLElement)[],
  code: string,
  name: string,
  facts: string | null,
  align: "start" | "end",
  bottom: number,
  codeStyle: Style,
): HTMLElement {
  const block = el(
    doc,
    "div",
    {
      position: "absolute",
      bottom: `${bottom}px`,
      [align === "start" ? "left" : "right"]: "34px",
      textAlign: align === "start" ? "left" : "right",
      font: `400 13.5px/1.4 ${FONT_UI}`,
      opacity: "0",
    },
    part,
  );
  const tag: Style = { display: "inline-block", padding: "6px 8px 5px", background: INK, color: TEXT_1, ...micro() };
  const big = el(doc, "div", { font: `700 176px/.78 ${FONT_DISPLAY}`, fontStretch: "87.5%", letterSpacing: "-0.005em", padding: "22px 16px 10px", ...codeStyle }, `${part}-code`);
  big.append(userText(doc, code));
  const small = el(doc, "div", tag, `${part}-sub`);
  small.append(userText(doc, name));
  if (facts !== null) small.append(doc.createTextNode(` \u00b7 ${facts}`));
  block.append(slashed(doc, label, tag), doc.createElement("br"), big, small);
  return block;
}

function barcodeSvg(doc: Document, seed: string, width: number, height: number, colour: string): SVGSVGElement {
  const svg = doc.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("width", String(width));
  svg.setAttribute("height", String(height));
  svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
  svg.setAttribute("shape-rendering", "crispEdges");
  const path = doc.createElementNS("http://www.w3.org/2000/svg", "path");
  path.setAttribute("d", barcodeBars(seed, width).map(([x, bar]) => `M${x} 0h${bar}v${height}h${-bar}Z`).join(""));
  path.setAttribute("fill", colour);
  svg.append(path);
  Object.assign(svg.style, { position: "absolute", inset: "0", display: "block" });
  return svg;
}

/** Builds every layer hidden in `root`; the caller animates them. */
export function buildJumpLayers(
  root: HTMLElement,
  geometry: JumpGeometry,
  source: string | null,
  destination: string | null,
  text: JumpText,
  options: JumpLayerOptions,
): JumpLayers {
  const doc = root.ownerDocument;
  const copy = relayText(doc);
  const { area } = geometry;
  const { bw, lag } = bandMeasures(geometry);
  const sourcePainters: Painters = [];
  const destinationPainters: Painters = [];
  const lift = geometry.footerLift;

  const stage = el(doc, "div", {
    position: "fixed",
    left: `${area.x}px`,
    top: `${area.y}px`,
    width: `${area.w}px`,
    height: `${area.h}px`,
    overflow: "hidden",
    contain: "strict",
    pointerEvents: "none",
  }, "stage");
  stage.setAttribute("aria-hidden", "true");

  const scrim = layer(el(doc, "div", { ...FILL, background: SCRIM, opacity: "0" }, "scrim"));

  // The departing place: colour, then the orange duotone with its slices.
  const src = slidingWindow(doc, geometry, "left", "source");
  layer(src.window);
  const depart = el(doc, "div", { ...FILL, transformOrigin: "0 0" });
  const departClip = bottomClip(doc);
  const srcColour = colourCanvas(doc, geometry, source, SCRIM, sourcePainters);
  const srcDuo = el(doc, "div", { ...FILL, overflow: "hidden", opacity: "0" });
  const srcSprite = duoSprite(doc, geometry, source, ORANGE, DIM_ORANGE, options.srcSlices, sourcePainters);
  srcDuo.append(srcSprite);
  departClip.inner.append(srcColour, srcDuo);
  depart.append(departClip.outer);
  const fromHud = codeBlock(
    doc,
    "from",
    text.fromIndex === null ? [copy.portal.from] : [copy.portal.from, copy.portal.node(text.fromIndex)],
    text.fromCode,
    text.fromLabel,
    null,
    "start",
    34 + lift,
    { background: INK, color: ORANGE },
  );
  src.content.append(depart, ...(options.quick ? [] : [fromHud]));

  // The destination: lime duotone right of the band, colour right of the lime.
  const dduo = slidingWindow(doc, geometry, "right", "destination-duotone");
  layer(dduo.window);
  const dduoZoom = el(doc, "div", { ...FILL, transformOrigin: "0 0" });
  dduoZoom.style.overflow = "hidden";
  const dstSprite = duoSprite(doc, geometry, destination, LIME, DIM_LIME, options.dstSlices, destinationPainters);
  dduoZoom.append(dstSprite);
  dduo.content.append(dduoZoom);

  const dcol = slidingWindow(doc, geometry, "right", "destination-colour");
  layer(dcol.window);
  const dcolZoom = el(doc, "div", { ...FILL, transformOrigin: "0 0" });
  const dcolClip = bottomClip(doc);
  dcolClip.inner.append(colourCanvas(doc, geometry, destination, SCRIM, destinationPainters));
  dcolZoom.append(dcolClip.outer);
  dcol.content.append(dcolZoom);

  // The TO code rides with the arriving place.
  const toHud = codeBlock(
    doc,
    "to",
    text.toIndex === null ? [copy.portal.to] : [copy.portal.to, copy.portal.node(text.toIndex)],
    text.toCode,
    text.toLabel,
    text.toMembers === null ? null : copy.portal.members(text.toMembers),
    "end",
    34,
    { background: LIME, color: INK },
  );
  if (!options.quick) dcol.content.append(toHud);

  // The band group: the hazard band, the orange hairline, the lime scan edge and the tape.
  const bandGroup = layer(el(doc, "div", { position: "absolute", top: "-12px", bottom: "-12px", left: "0", width: "0" }, "band-group"));
  const skewed = (left: number, width: number, background: string, part: string, extra: Style = {}) =>
    el(
      doc,
      "div",
      { position: "absolute", top: "0", bottom: "0", left: `${left}px`, width: `${width}px`, background, transform: `skewX(${BAND_SKEW_DEG}deg)`, ...extra },
      part,
    );
  const band = skewed(0, bw, BAND, "band", { boxShadow: BAND_EDGE });
  const hairline = skewed(bw, 7, ORANGE, "band-edge");
  const edge = skewed(bw + lag - 32, 64, EDGE, "scan-edge");
  const tapeLength = 1_040 * geometry.ky;
  const tape = el(
    doc,
    "div",
    {
      position: "absolute",
      left: `${bw / 2 - tapeLength / 2}px`,
      top: `${area.h / 2}px`,
      width: `${tapeLength}px`,
      height: "24px",
      display: "flex",
      alignItems: "center",
      paddingLeft: "16px",
      overflow: "hidden",
      whiteSpace: "nowrap",
      background: INK,
      color: LIME,
      font: `600 10.5px/1 ${FONT_MONO}`,
      letterSpacing: "0.22em",
      textTransform: "uppercase",
      fontVariantLigatures: "none",
      transform: "rotate(-76.91deg)",
    },
    "tape",
  );
  const sealed = text.encrypted ? `${copy.encryption.short} \u25b8 ` : "";
  tape.textContent = `${copy.portal.tape(text.fromCode, text.toCode)}${sealed}`.repeat(6);
  bandGroup.append(...(options.quick ? [band, hairline] : [edge, band, hairline, tape]));

  const tones = { lime: LIME, orange: ORANGE, paper: PAPER } as const;
  const blocks = options.blocks.map((block) =>
    layer(
      el(doc, "div", {
        position: "absolute",
        left: `${block.x * geometry.kx}px`,
        top: `${block.y * geometry.ky}px`,
        width: `${block.w * geometry.kx}px`,
        height: `${block.h * geometry.ky}px`,
        background: tones[block.tone],
        opacity: "0",
      }, "block"),
    ),
  );
  const slashes = options.slashes.map((slash) =>
    layer(
      el(doc, "div", {
        position: "absolute",
        left: "0",
        top: `${slash.y * geometry.ky}px`,
        width: `${slash.w * geometry.kx}px`,
        height: `${slash.h}px`,
        background: LIME,
        transform: `translateX(${area.w + 200}px)`,
      }, "slash"),
    ),
  );

  // Scanlines and grain over the unresolved part (left of the colour window).
  const scan = slidingWindow(doc, geometry, "left", "scan");
  layer(scan.window);
  scan.content.append(scanCanvas(doc, geometry, options.grain));
  scan.content.style.opacity = "0";

  const vignette = layer(el(doc, "div", { ...FILL, opacity: "0" }, "vignette"));
  vignette.append(vignetteCanvas(doc, geometry));

  // The HUD: brackets, the title with the route packet, the log.
  const hud = layer(el(doc, "div", { ...FILL, opacity: "0" }, "hud"));
  const bracket = (corner: "tl" | "tr" | "bl" | "br") => {
    const [v, h] = [corner[0] === "t" ? "top" : "bottom", corner[1] === "l" ? "left" : "right"];
    const offset = corner === "bl" ? 18 + lift : 18;
    return el(doc, "i", {
      position: "absolute",
      [v]: `${offset}px`,
      [h]: "18px",
      width: "30px",
      height: "30px",
      border: `0 solid ${LIME}`,
      [`border${v[0].toUpperCase()}${v.slice(1)}Width`]: "2px",
      [`border${h[0].toUpperCase()}${h.slice(1)}Width`]: "2px",
    });
  };
  hud.append(bracket("tl"), bracket("tr"), bracket("bl"), bracket("br"));
  const title = el(doc, "div", { position: "absolute", top: "34px", left: "34px", padding: "12px 14px", background: PANEL }, "title");
  const kicker = slashed(doc, copy.portal.kicker, { color: TEXT_2, ...micro() });
  const route = el(doc, "div", { marginTop: "9px", display: "flex", alignItems: "center", gap: "10px", font: `700 30px/1 ${FONT_DISPLAY}`, fontStretch: "87.5%", letterSpacing: "0.04em" });
  const routeA = el(doc, "span", { color: ORANGE });
  routeA.append(userText(doc, text.fromCode));
  const line = el(doc, "span", { position: "relative", width: "120px", height: "2px", background: ROUTE });
  const packet = el(doc, "span", { position: "absolute", top: "-4px", left: "0", width: "10px", height: "10px", background: PACKET, boxShadow: PACKET_GLOW });
  line.append(packet);
  const routeB = el(doc, "span", { color: LIME });
  routeB.append(userText(doc, text.toCode));
  route.append(routeA, line, routeB);
  title.append(kicker, route);

  const log = el(doc, "ol", {
    position: "absolute",
    top: "34px",
    right: "34px",
    width: "340px",
    margin: "0",
    padding: "12px 14px 10px",
    listStyle: "none",
    background: PANEL,
    color: TEXT_2,
    font: `500 10.5px/1 ${FONT_MONO}`,
    letterSpacing: "0.08em",
    textTransform: "uppercase",
    fontVariantLigatures: "none",
  }, "log");
  const row = (label: string, detail: HTMLElement | string, status: HTMLElement | string, header: boolean, part: string) => {
    const item = el(doc, header ? "li" : "div", { display: "flex", gap: "10px", height: header ? "20px" : "19px", alignItems: "center", whiteSpace: "nowrap", ...(header ? { borderBottom: `1px solid ${LINE_1}`, marginBottom: "6px", color: TEXT_3 } : {}) }, part);
    const name = el(doc, "span", { color: TEXT_3, width: "38px", flex: "none" });
    name.textContent = label;
    const rest = el(doc, "span", { flex: "1", overflow: "hidden", color: TEXT_3 });
    rest.append(detail);
    if (!header) rest.append(doc.createTextNode(LEADERS));
    const mark = el(doc, "em", { fontStyle: "normal", color: LIME });
    mark.append(status);
    item.append(name, rest, mark);
    return item;
  };
  const logStatus = text.encrypted ? copy.encryption.short : "";
  log.append(row(copy.portal.log, `${text.fromCode} \u2192 ${text.toCode}`, logStatus, true, "log-head"));
  const lines: Array<[string, HTMLElement | string, HTMLElement | string]> = [
    [copy.portal.from, userText(doc, text.fromLabel), userText(doc, text.fromCode)],
    [copy.portal.to, userText(doc, text.toLabel), userText(doc, text.toCode)],
    [copy.portal.route, copy.portal.peerToPeer, copy.portal.local],
    [copy.portal.open, "", copy.portal.ok],
  ];
  // Each row types in through a sliding window (the list item) over the row, which stays in place.
  const logLines = lines.map(([label, detail, status]) => {
    const outer = el(doc, "li", { display: "block", overflow: "hidden", height: "19px", transform: "translateX(-100%)" });
    const inner = row(label, detail, status, false, "log-row");
    inner.style.transform = "translateX(100%)";
    outer.append(inner);
    log.append(outer);
    return { outer, inner };
  });
  hud.append(title, log);

  // The progress bar: a barcode filling left to right, "RESOLVING ISTANBUL".
  const prog = layer(el(doc, "div", { position: "absolute", left: "50%", top: "auto", bottom: "36px", width: "300px", marginLeft: "-150px", padding: "10px 12px 9px", background: PANEL, opacity: "0" }, "progress"));
  const bars = el(doc, "div", { position: "relative", height: "20px" });
  bars.append(barcodeSvg(doc, `prog-${text.toCode}`, 276, 20, TEXT_3));
  const fillOuter = el(doc, "div", { ...FILL, overflow: "hidden", transform: "translateX(-100%)" });
  const fillInner = el(doc, "div", { ...FILL, transform: "translateX(100%)" });
  fillInner.append(barcodeSvg(doc, `prog-${text.toCode}`, 276, 20, LIME));
  fillOuter.append(fillInner);
  bars.append(fillOuter);
  const caption = el(doc, "div", { marginTop: "8px", color: TEXT_2, ...micro() }, "progress-caption");
  const [lead, tail] = aroundName(copy.portal.resolving);
  caption.append(doc.createTextNode(lead), userText(doc, text.toLabel), doc.createTextNode(tail));
  prog.append(bars, caption);

  stage.append(scrim, src.window, dduo.window, dcol.window, bandGroup);
  if (!options.quick) stage.append(...blocks, ...slashes, scan.window, vignette, hud, prog);
  root.append(stage);

  return {
    stage,
    scrim,
    vignette,
    src,
    depart,
    departClip,
    srcDuo,
    srcSprite,
    fromHud,
    dduo,
    dduoZoom,
    dstSprite,
    dcol,
    dcolZoom,
    dcolClip,
    bandGroup,
    blocks,
    slashes,
    scan,
    toHud,
    hud,
    packet,
    logLines,
    prog,
    fill: { outer: fillOuter, inner: fillInner },
    paintLate(side, key) {
      for (const paint of side === "source" ? sourcePainters : destinationPainters) paint(key);
    },
  };
}
