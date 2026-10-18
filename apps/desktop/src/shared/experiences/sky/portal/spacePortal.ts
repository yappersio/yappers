// Open Sky's Space portal, "An iris in the clouds" (design-system 4.1, 5.3;
// ported from the mockup's `renderPortal(p)`, docs/design/mockups/sky/
// index.html "PORTAL"). Every layer is built hidden at Prepare from baked
// textures and animated with transform and opacity only, sampled from the
// mockup's curves into 33-offset keyframes (curves.ts):
//
//   phase A (0 to the iris's completion at 924, then held)
//     the old regions sink 14 px and fade out by `coverAt` 264;
//     the old world zooms 1 to 1.12 while its blurred copy fades in;
//     the cloud veil rides in from the left and drifts on;
//     the iris (a lens: an `overflow: hidden` circle scaled by r / 330 with
//     the new world counter-scaled inside it, settling from 1.22 to 1) opens
//     from the activated window, pops open, lingers and rushes out, its
//     centre gliding to (W / 2, 0.54 H); the cloud rim, the warm glow and the
//     rays (the portal's one `screen` layer) ride it through 924 ms and fade
//     on the mockup's own curves; the title card names the destination while
//     the iris lingers;
//     the sky bar stays on top (a static mirror of the title strip, the
//     chosen window already the current one, as in the mockup).
//   phase B (from `revealAt`, nominally 814 to 1454)
//     the iris covers the window, so the live world under it is the
//     destination: the lens, the veil and the blurred world give way to it
//     at once (the same picture, drifted and zoomed alike), the world settles
//     to zoom 1 with the iris, its tilt-shift copy and light fade in, and the
//     new regions rise on the soft spring (nav body, stage, context 40 ms
//     apart) while the rim, glow and rays finish their own curves. Nothing
//     fades back in.
//
// Lengths scale with the window (design-system 4, "Scaling"): horizontal
// ones by W / 1440, vertical ones by H / 900, radii by R_end / 1500. Raw
// colours and durations are allowed in this module (plan 6.6).

import { experienceSkyMessages as enSky } from "../../../../i18n/catalogs/en/experienceSky";
import { experienceSkyMessages as trSky } from "../../../../i18n/catalogs/tr/experienceSky";
import { syncSwitcherScroll } from "../../../../app/shell/useSwitcherScroller";
import type { LookId } from "../../../theme/experiences";
import type {
  PortalContext,
  PortalDirector,
  PortalRequest,
  PreparedPortal,
  TextureCache,
} from "../../../theme/themePack";
import { titleTextLang } from "../../../theme/userTextLang";
import { choreograph, type Choreography, type LayerAnimation } from "../../../ui/motion/choreograph";
import { bakeWorld, currentWorldTarget, worldKey } from "../../../ui/portal/worldBakeQueue";
import {
  IRIS_END_MS,
  IRIS_START_MS,
  MOCKUP_TRAVEL_MS,
  REGION_REVEAL_MS,
  REGION_STAGGER_MS,
  RIM_R0,
  RIM_SIZE,
  SKY_TIMING,
  VEIL_H,
  VEIL_W,
  clamp01,
  destinationZoom,
  glowOpacity,
  irisCentre,
  irisQ,
  irisRadius,
  raysOpacity,
  sampleOffsets,
  sampleRange,
  titleCard,
  veilX,
  worldZoom,
} from "./curves";
import {
  TEXTURE_CSS,
  drawTexture,
  ensureSkyTexture,
  followLayer,
  gradeCanvasDusk,
  portalLayer,
  rowPositions,
  skyTextureKey,
  textureCanvas,
  type SkyTextureKind,
} from "./layers";
import { syncAnatomy } from "../../../ui/anatomy";

/** The iris's reference radius at the corners of 1440 x 900 (`R_end_ref`). */
const R_END_REF = 1_500;
/** The clip sits inside the rim by this much (the mockup's `clipR = r - 10`). */
const LENS_INSET = 10;
/** The lens element's radius at scale 1. */
const LENS_R = RIM_R0;
/** The world canvases are 1.5 % oversized on every side (the mockup's `.world__img`, `inset: -1.5%`). */
const WORLD_BLEED = 0.015;
/** The world slots zoom about this point (`.world__place`, `transform-origin: 50% 46%`). */
const WORLD_ORIGIN_Y = 0.46;
/** The soft spring of the mockup's sheet rise (`--ease-spring-soft`). */
const SPRING_SOFT =
  "linear(0, 0.0694, 0.2212, 0.3965, 0.5618, 0.7015, 0.8104, 0.8901, 0.9447, 0.9796, 1.0001, 1.0106, 1.0147, 1.0149, 1.0132, 1.0107, 1.008, 1.0057, 1.0038, 1.0023, 1.0013, 1.0006, 1.0002, 0.9999, 1)";
const EASE_OUT_CUBIC = "cubic-bezier(0.33, 1, 0.68, 1)";
const EASE_IN_OUT_CUBIC = "cubic-bezier(0.65, 0, 0.35, 1)";

// ---------------------------------------------------------------------------
// Geometry.

export interface PortalGeometry {
  w: number;
  h: number;
  /** Horizontal, vertical and radial scale against the reference window. */
  kx: number;
  ky: number;
  kr: number;
  /** The radius that covers every corner at this window. */
  rEnd: number;
  origin: { x: number; y: number };
  focus: { x: number; y: number };
}

export function portalGeometry(req: PortalRequest, ctx: PortalContext): PortalGeometry {
  const { w, h } = ctx.viewport;
  const rEnd = Math.max(R_END_REF, (1.1 * Math.hypot(w, h)) / 2);
  const focus = { x: w / 2, y: 0.54 * h };
  const rect = req.from.origin ?? switcherOrigin(req, ctx);
  const origin = rect === null ? focus : { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
  return { w, h, kx: w / 1_440, ky: h / 900, kr: rEnd / R_END_REF, rEnd, origin, focus };
}

/** Whether a switcher item is hidden behind the row's "+N" window. */
function overflowed(item: Element): boolean {
  return item.closest("[data-overflow]") !== null;
}

/**
 * The destination's window in the places row, in zoomed CSS px, when the
 * request carries no origin: a Prepare from pointer intent or focus is built
 * before the click, and a Space's arrival key is its switcher item's id. A
 * Space behind the "+N" window opens from that window.
 */
function switcherOrigin(req: PortalRequest, ctx: PortalContext): DOMRect | null {
  const item = ctx.regions.chrome.querySelector(`[data-switcher-item="${CSS.escape(req.arrivalKey)}"]`);
  if (item === null) return null;
  const shown = overflowed(item) ? ctx.regions.chrome.querySelector("[data-switcher-more]") : item;
  if (shown === null) return null;
  const rect = shown.getBoundingClientRect();
  const zoom = ctx.root.ownerDocument.defaultView === null ? 1 : ctx.root.ownerDocument.defaultView.innerWidth / ctx.viewport.w;
  return new DOMRect(rect.x / zoom, rect.y / zoom, rect.width / zoom, rect.height / zoom);
}

const px = (value: number) => `${Math.round(value * 100) / 100}px`;
const num = (value: number) => Math.round(value * 10_000) / 10_000;

/** The iris at `t` ms of phase A's timeline (the full portal's curve, scaled). */
export function irisAt(t: number, geometry: PortalGeometry): { q: number; r: number; c: { x: number; y: number } } {
  const q = irisQ(t);
  return { q, r: irisRadius(q) * geometry.kr, c: irisCentre(q, geometry.origin, geometry.focus) };
}

// ---------------------------------------------------------------------------
// Layers.

/** A canvas layer showing a portal texture, positioned by transform from the viewport's origin. */
async function textureLayer(
  doc: Document,
  part: string,
  key: string,
  textures: TextureCache,
  css: { w: number; h: number },
): Promise<HTMLDivElement> {
  const layer = portalLayer(doc, part);
  layer.style.inset = "auto";
  layer.style.left = "0px";
  layer.style.top = "0px";
  layer.style.width = px(css.w);
  layer.style.height = px(css.h);
  layer.style.transformOrigin = "50% 50%";
  layer.append(await textureCanvas(doc, key, textures, css));
  return layer;
}

/**
 * A world as the live slots show it: a viewport-sized box holding a drift
 * box (which takes the world's paused drift at Commit) with the world's
 * canvas 1.5 % oversized inside it.
 */
function worldView(
  doc: Document,
  canvas: HTMLCanvasElement,
  geometry: PortalGeometry,
): { view: HTMLDivElement; drift: HTMLDivElement } {
  const view = doc.createElement("div");
  view.dataset.part = "world-view";
  syncAnatomy(view);
  view.style.position = "absolute";
  view.style.left = "0px";
  view.style.top = "0px";
  view.style.width = px(geometry.w);
  view.style.height = px(geometry.h);
  view.style.transformOrigin = "0 0";
  const drift = doc.createElement("div");
  drift.dataset.part = "world-drift";
  syncAnatomy(drift);
  drift.style.position = "absolute";
  drift.style.inset = "0";
  canvas.style.position = "absolute";
  canvas.style.maxWidth = "none";
  canvas.style.left = px(-WORLD_BLEED * geometry.w);
  canvas.style.top = px(-WORLD_BLEED * geometry.h);
  canvas.style.width = px((1 + 2 * WORLD_BLEED) * geometry.w);
  canvas.style.height = px((1 + 2 * WORLD_BLEED) * geometry.h);
  drift.append(canvas);
  view.append(drift);
  return { view, drift };
}

/**
 * The destination world inside the lens, plain as the mockup's `#pdestImg`
 * (the live slot's tilt-shift copy and light fade in once the lens gives
 * way): a clone of the cached bitmap, or a copy graded at dusk for an
 * artwork, as the live slot shows it.
 */
async function lensWorld(
  doc: Document,
  key: string | null,
  textures: TextureCache,
  geometry: PortalGeometry,
  dusk: boolean,
): Promise<HTMLCanvasElement> {
  if (key === null || !textures.has(key)) return doc.createElement("canvas");
  if (!dusk) return textureCanvas(doc, key, textures, { w: geometry.w, h: geometry.h });
  const canvas = doc.createElement("canvas");
  drawTexture(canvas, key, textures, { dusk: true });
  return canvas;
}

/**
 * World A's blurred copy: the cached glass copy of the old world (1/8 of the
 * window, blurred once in the effects worker, 4.1's recipe), drawn small with
 * the mockup's desaturation (and the dusk grade of an artwork) and shown
 * stretched. Null when it is not cached.
 */
function blurredCopy(doc: Document, key: string | null, textures: TextureCache, dusk: boolean): HTMLCanvasElement | null {
  const bitmap = key === null ? null : textures.get(key);
  if (bitmap === null) return null;
  const canvas = doc.createElement("canvas");
  canvas.width = bitmap.width;
  canvas.height = bitmap.height;
  const ctx = canvas.getContext("2d");
  if (ctx === null) return null;
  ctx.filter = "saturate(0.85)";
  ctx.drawImage(bitmap, 0, 0);
  ctx.filter = "none";
  if (dusk) gradeCanvasDusk(canvas);
  return canvas;
}

/** The world's paused drift, read at Commit once the engine has paused the loops. */
function worldDrift(ctx: PortalContext): string {
  const layer = ctx.world.slotA().closest('[data-part="world-layer"]');
  return layer === null ? "none" : getComputedStyle(layer).transform;
}

/** The live bar's hooks the mirror must not repeat. */
const MIRROR_KEYS = ["data-switcher-item", "data-switcher-more", "data-focus-target", "data-focus-origin"] as const;

/**
 * A static copy of the title strip with the chosen window already current
 * (the mockup's sky bar over the portal); a Space behind the "+N" window
 * travels from that window.
 */
function mirrorClone(chrome: HTMLElement, arrivalKey: string): HTMLElement {
  const clone = chrome.cloneNode(true) as HTMLElement;
  clone.removeAttribute("data-region");
  clone.removeAttribute("aria-label");
  clone.style.position = "absolute";
  clone.style.left = "0px";
  clone.style.top = "0px";
  clone.style.width = "100%";
  // A clone's canvases are blank: copy the place windows' pictures across.
  const sources = chrome.querySelectorAll("canvas");
  clone.querySelectorAll("canvas").forEach((copy, index) => {
    const source = sources[index];
    if (source === undefined || source.width === 0 || source.height === 0) return;
    copy.width = source.width;
    copy.height = source.height;
    copy.getContext("2d")?.drawImage(source, 0, 0);
  });
  const chosen = clone.querySelector<HTMLElement>(`[data-switcher-item="${CSS.escape(arrivalKey)}"]`);
  if (chosen !== null) {
    for (const item of clone.querySelectorAll('[data-scope="switcher"][data-part="item"]')) item.removeAttribute("aria-current");
    const travelling = overflowed(chosen) ? clone.querySelector<HTMLElement>("[data-switcher-more]") : chosen;
    if (travelling === chosen) chosen.setAttribute("aria-current", "page");
    if (travelling !== null) travelling.dataset.travelling = "";
  }
  for (const element of clone.querySelectorAll("[id]")) element.removeAttribute("id");
  for (const name of MIRROR_KEYS) for (const element of clone.querySelectorAll(`[${name}]`)) element.removeAttribute(name);
  return clone;
}

const SWITCHER_LIST = '[data-scope="switcher"][data-part="list"]';

/**
 * The mirror's windows that the chosen window's growth moved glide from
 * where the live bar has them (the live row's rule, FLIP on the spring).
 */
function mirrorFollows(chrome: HTMLElement, strip: HTMLElement): LayerAnimation[] {
  const live = chrome.querySelector(SWITCHER_LIST);
  const mirror = strip.querySelector(SWITCHER_LIST);
  if (live === null || mirror === null) return [];
  const keyOf = (entry: HTMLElement) => (entry.dataset.kind === "more" ? "more" : (entry.dataset.index ?? null));
  const from = rowPositions(live, keyOf);
  const glides: LayerAnimation[] = [];
  for (const entry of mirror.querySelectorAll<HTMLElement>(':scope > [data-part="entry"]:not([data-overflow])')) {
    const key = keyOf(entry);
    const before = key === null ? undefined : from.get(key);
    if (before !== undefined && before !== entry.offsetLeft) glides.push(followLayer(entry, before - entry.offsetLeft));
  }
  return glides;
}

/**
 * The mirror's layer: inert, over the whole viewport as a `hub-shell`
 * container, so the bar's responsive rules apply to the copy as to the live
 * bar.
 */
function stripLayer(doc: Document): HTMLDivElement {
  const layer = portalLayer(doc, "strip");
  layer.inert = true;
  layer.style.setProperty("container", "hub-shell / size");
  return layer;
}

/** A name in the title card, in its own language (a Turkish name keeps its dotted capitals). */
function nameSpan(doc: Document, text: string): HTMLSpanElement {
  const span = doc.createElement("span");
  const lang = titleTextLang(text);
  if (lang !== undefined) span.lang = lang;
  span.textContent = text;
  return span;
}

/** The destination title card: "FROM -> TO", the name in Monda 60, the facts the backend reported. */
function titleLayer(doc: Document, req: PortalRequest): HTMLDivElement {
  const layer = portalLayer(doc, "title");
  layer.style.inset = "auto";
  layer.style.left = "0px";
  layer.style.top = "0px";
  const lang = doc.documentElement.lang.toLowerCase().startsWith("tr") ? "tr" : "en";
  const text = lang === "tr" ? trSky.portal : enSky.portal;
  const halo = doc.createElement("div");
  halo.dataset.part = "halo";
  syncAnatomy(halo);
  const from = doc.createElement("div");
  from.dataset.part = "from";
  syncAnatomy(from);
  from.dataset.type = "kicker";
  const arrow = doc.createElementNS("http://www.w3.org/2000/svg", "svg");
  arrow.setAttribute("viewBox", "0 0 24 24");
  arrow.setAttribute("width", "14");
  arrow.setAttribute("height", "14");
  arrow.dataset.part = "arrow";
  syncAnatomy(arrow);
  const path = doc.createElementNS("http://www.w3.org/2000/svg", "path");
  path.setAttribute("d", "M5 12h14M12 5l7 7-7 7");
  arrow.append(path);
  from.append(nameSpan(doc, req.from.label), arrow, nameSpan(doc, req.to.label));
  const name = doc.createElement("div");
  name.dataset.part = "name";
  syncAnatomy(name);
  name.dataset.type = "display";
  name.append(nameSpan(doc, req.to.label));
  layer.append(halo, from, name);
  // The mockup's facts pill (`.portal__peers`) with the facts the backend reported; none, no pill.
  const facts: string[] = [];
  if (req.to.facts?.members !== undefined) facts.push(text.members(req.to.facts.members));
  if (req.to.facts?.channels !== undefined) facts.push(text.channels(req.to.facts.channels));
  if (facts.length > 0) {
    const pill = doc.createElement("div");
    pill.dataset.part = "facts";
    syncAnatomy(pill);
    for (const [index, fact] of facts.entries()) {
      if (index > 0) {
        const rule = doc.createElement("span");
        rule.dataset.part = "rule";
        syncAnatomy(rule);
        pill.append(rule);
      }
      const span = doc.createElement("span");
      span.textContent = fact;
      pill.append(span);
    }
    layer.append(pill);
  }
  return layer;
}

// ---------------------------------------------------------------------------
// Keyframes.

function frames(times: readonly number[], frame: (t: number) => Keyframe): Keyframe[] {
  const offsets = sampleOffsets(times.length);
  return times.map((t, index) => ({ ...frame(t), offset: offsets[index] }));
}

/**
 * The lens and its content are sampled finer: each is interpolated on its
 * own between samples, and their product (the world's zoom on screen) must
 * stay exact, so the live world can take over from the lens at any moment.
 */
const LENS_SAMPLES = 97;

/** Samples [from, to] ms into `frame` keyframes (33 by default), timed to play exactly over that span. */
export function sampled(
  element: Element,
  from: number,
  to: number,
  frame: (t: number) => Keyframe,
  samples?: number,
): LayerAnimation {
  const times = sampleRange(from, to, (t) => t, samples);
  return {
    element,
    keyframes: frames(times, frame),
    timing: { delay: from, duration: Math.max(1, to - from), easing: "linear", fill: "both" },
  };
}

/** Hides a layer from the start of its phase on. */
function hidden(element: Element): LayerAnimation {
  return { element, keyframes: [{ opacity: 0 }, { opacity: 0 }], timing: { duration: 1, fill: "both" } };
}

type Point = { x: number; y: number };

/** The lens (the iris's clip) at radius `r` around `c`. */
export function lensTransformAt(r: number, c: Point): string {
  const k = Math.max(0.001, (r - LENS_INSET) / LENS_R);
  return `translate(${px(c.x - LENS_R)}, ${px(c.y - LENS_R)}) scale(${num(k)})`;
}

/** The world view inside the lens: counter-scaled so it stays put on screen, zoomed by `zoom` about the iris centre. */
export function lensContentTransformAt(r: number, c: Point, zoom: number): string {
  const k = Math.max(0.001, (r - LENS_INSET) / LENS_R);
  const s = zoom / k;
  return `translate(${px(LENS_R - s * c.x)}, ${px(LENS_R - s * c.y)}) scale(${num(s)})`;
}

/** A ring texture of `size` centred on `c`, scaled with the iris (and turned by `degrees`). */
export function ringTransformAt(r: number, c: Point, size: number, degrees = 0): string {
  const turn = degrees === 0 ? "" : ` rotate(${num(degrees)}deg)`;
  return `translate(${px(c.x - size / 2)}, ${px(c.y - size / 2)})${turn} scale(${num(r / RIM_R0)})`;
}

function lensTransform(t: number, geometry: PortalGeometry): string {
  const { r, c } = irisAt(t, geometry);
  return lensTransformAt(r, c);
}

function lensContentTransform(t: number, geometry: PortalGeometry): string {
  const { q, r, c } = irisAt(t, geometry);
  return lensContentTransformAt(r, c, destinationZoom(q));
}

function ringTransform(t: number, geometry: PortalGeometry, size: number, rotate = false): string {
  const { r, c } = irisAt(t, geometry);
  return ringTransformAt(r, c, size, rotate ? (t / MOCKUP_TRAVEL_MS) * 24 : 0);
}

// ---------------------------------------------------------------------------
// The director.

export interface IrisScene {
  geometry: PortalGeometry;
  /** Every layer this preparation built, in stacking order. */
  layers: HTMLElement[];
  blurA: HTMLDivElement | null;
  veil: HTMLDivElement | null;
  lensFrame: HTMLDivElement;
  lens: HTMLDivElement;
  /** The destination world inside the lens (a world view). */
  lensContent: HTMLDivElement;
  glow: HTMLDivElement | null;
  rim: HTMLDivElement;
  rays: HTMLDivElement | null;
  title: HTMLDivElement | null;
  strip: HTMLDivElement | null;
  /** Resolves `cover()`: an unrendered element whose animation ends at `coverAt`. */
  marker: HTMLDivElement;
  /** The drift boxes that take the world's paused drift at Commit. */
  drifts: HTMLDivElement[];
}

export interface IrisSceneOptions {
  /** The quick portal has no blurred world, veil, rays, glow or card. */
  full: boolean;
  /** The handoff keeps the veil without the rest. */
  veil?: boolean;
}

export interface SceneTextures {
  look: LookId;
  dpr: number;
  destination: string | null;
  /** World A's glass copy (1/8 of the window, blurred), when cached. */
  blurred: string | null;
}

/** The textures a scene needs; missing ones are baked now (the quick portal skips the slow ones). */
export async function sceneTextures(req: PortalRequest, ctx: PortalContext, options: IrisSceneOptions): Promise<SceneTextures> {
  const look = ctx.look;
  const dpr = ctx.viewport.dpr;
  const kinds: SkyTextureKind[] = options.full
    ? ["sky-rim", "sky-veil", "sky-rays", "sky-glow"]
    : options.veil === true
      ? ["sky-rim", "sky-veil"]
      : ["sky-rim"];
  const target = currentWorldTarget();
  const [destination] = await Promise.all([
    bakeWorld(req.to.place, target, "resident").catch(() => null),
    ...kinds.map((kind) => ensureSkyTexture(kind, look, dpr, ctx.textures).catch(() => null)),
  ]);
  const blurred = options.full ? worldKey(req.from.place, target, "world-glass") : null;
  return { look, dpr, destination, blurred: blurred !== null && ctx.textures.has(blurred) ? blurred : null };
}

/** Builds the scene's layers hidden in the preparation's root. */
export async function buildIrisScene(
  req: PortalRequest,
  ctx: PortalContext,
  textures: SceneTextures,
  options: IrisSceneOptions,
): Promise<IrisScene> {
  const doc = ctx.root.ownerDocument;
  const geometry = portalGeometry(req, ctx);
  const key = (kind: SkyTextureKind) => skyTextureKey(kind, textures.look, textures.dpr);
  const drifts: HTMLDivElement[] = [];
  let blurA: HTMLDivElement | null = null;
  const dusk = (_place: PortalRequest["to"]["place"]) => false; // New catalog images are already look-authored.
  const copy = options.full ? blurredCopy(doc, textures.blurred, ctx.textures, dusk(req.from.place)) : null;
  if (copy !== null) {
    blurA = portalLayer(doc, "world-blur");
    blurA.style.transformOrigin = `50% ${WORLD_ORIGIN_Y * 100}%`;
    const { view, drift } = worldView(doc, copy, geometry);
    drifts.push(drift);
    blurA.append(view);
  }
  const [veil, destination, glow, rim, rays] = await Promise.all([
    options.full || options.veil === true
      ? textureLayer(doc, "veil", key("sky-veil"), ctx.textures, { w: VEIL_W * geometry.kx, h: VEIL_H * geometry.ky })
      : null,
    lensWorld(doc, textures.destination, ctx.textures, geometry, dusk(req.to.place)),
    options.full ? textureLayer(doc, "glow", key("sky-glow"), ctx.textures, TEXTURE_CSS["sky-glow"]) : null,
    textureLayer(doc, "rim", key("sky-rim"), ctx.textures, { w: RIM_SIZE, h: RIM_SIZE }),
    options.full ? textureLayer(doc, "rays", key("sky-rays"), ctx.textures, { w: RIM_SIZE, h: RIM_SIZE }) : null,
  ]);
  if (veil !== null) veil.style.top = px(-50 * geometry.ky);
  const lensFrame = portalLayer(doc, "lens-frame");
  const lens = doc.createElement("div");
  lens.dataset.part = "lens";
  syncAnatomy(lens);
  lens.style.width = px(LENS_R * 2);
  lens.style.height = px(LENS_R * 2);
  const { view: lensContent, drift: lensDrift } = worldView(doc, destination, geometry);
  drifts.push(lensDrift);
  lens.append(lensContent);
  lensFrame.append(lens);
  const title = options.full ? titleLayer(doc, req) : null;
  const strip = req.kind === "handoff" ? null : stripLayer(doc);
  // Rendered but empty (no layer, no compositing to fail): a hidden element's animation still ends on time.
  const marker = doc.createElement("div");
  marker.dataset.part = "marker";
  syncAnatomy(marker);
  marker.style.position = "absolute";
  marker.style.width = "0px";
  marker.style.height = "0px";
  const layers = [blurA, veil, lensFrame, glow, rim, rays, title, strip].filter(
    (layer): layer is HTMLDivElement => layer !== null,
  );
  for (const layer of layers) ctx.root.append(layer);
  ctx.root.append(marker);
  return { geometry, layers, blurA, veil, lensFrame, lens, lensContent, glow, rim, rays, title, strip, marker, drifts };
}

function regionParts(ctx: PortalContext): { nav: HTMLElement[]; stage: HTMLElement[]; context: HTMLElement[] } {
  return { nav: ctx.regions.nav.parts, stage: ctx.regions.stage.parts, context: ctx.regions.context.parts };
}

/** Phase A of the full portal (exported for the phase tests). */
export function fullPhaseA(scene: IrisScene, ctx: PortalContext): LayerAnimation[] {
  const { geometry } = scene;
  const { coverAt } = SKY_TIMING;
  const parts = regionParts(ctx);
  const regions = [...parts.nav, ...parts.stage, ...parts.context].map(
    (element): LayerAnimation => ({
      element,
      keyframes: [
        { opacity: 1, transform: "translateY(0)" },
        { opacity: 0, transform: `translateY(${px(14 * geometry.ky)})` },
      ],
      timing: { duration: coverAt, easing: EASE_OUT_CUBIC },
    }),
  );
  const zoomEnd = 0.62 * MOCKUP_TRAVEL_MS;
  const layers: LayerAnimation[] = [
    ...regions,
    {
      element: ctx.world.slotA(),
      keyframes: [{ transform: "scale(1)" }, { transform: `scale(${num(worldZoom(zoomEnd))})` }],
      timing: { duration: zoomEnd, easing: EASE_IN_OUT_CUBIC },
    },
    { element: scene.lensFrame, keyframes: [{ opacity: 0 }, { opacity: 1 }], timing: { delay: IRIS_START_MS, duration: 30, fill: "both" } },
    sampled(scene.lens, IRIS_START_MS, IRIS_END_MS, (t) => ({ transform: lensTransform(t, geometry) }), LENS_SAMPLES),
    sampled(
      scene.lensContent,
      IRIS_START_MS,
      IRIS_END_MS,
      (t) => ({ transform: lensContentTransform(t, geometry) }),
      LENS_SAMPLES,
    ),
    sampled(scene.rim, IRIS_START_MS, IRIS_END_MS, (t) => ({
      transform: ringTransform(t, geometry, RIM_SIZE),
      opacity: clamp01((t - IRIS_START_MS) / 70),
    })),
    { element: scene.marker, keyframes: [{ opacity: 0 }, { opacity: 0 }], timing: { duration: coverAt } },
  ];
  if (scene.blurA !== null) {
    layers.push({
      element: scene.blurA,
      keyframes: [
        { transform: "scale(1)", opacity: 0 },
        { transform: `scale(${num(worldZoom(zoomEnd))})`, opacity: 1 },
      ],
      timing: { duration: zoomEnd, easing: EASE_IN_OUT_CUBIC },
    });
  }
  if (scene.veil !== null) {
    layers.push(sampled(scene.veil, 0, IRIS_END_MS, (t) => ({ transform: `translateX(${px(veilX(t) * geometry.kx)})` })));
  }
  if (scene.glow !== null) {
    layers.push(
      sampled(scene.glow, IRIS_START_MS, IRIS_END_MS, (t) => ({
        transform: ringTransform(t, geometry, TEXTURE_CSS["sky-glow"].w),
        opacity: glowOpacity(irisQ(t)),
      })),
    );
  }
  if (scene.rays !== null) {
    layers.push(
      sampled(scene.rays, IRIS_START_MS, IRIS_END_MS, (t) => ({
        transform: ringTransform(t, geometry, RIM_SIZE, true),
        opacity: raysOpacity(irisQ(t)),
      })),
    );
  }
  if (scene.title !== null) {
    layers.push(
      sampled(scene.title, IRIS_START_MS, IRIS_END_MS, (t) => {
        const { r, c } = irisAt(t, geometry);
        const card = titleCard(irisQ(t));
        return {
          transform: `translate(${px(c.x)}, ${px(c.y + r * 0.2 + card.rise)}) scale(${num(card.scale)})`,
          opacity: card.opacity,
        };
      }),
    );
  }
  return layers;
}

/** What a live world slot draws over its place: the tilt-shift copy and the light. */
const SLOT_OVERLAYS = '[data-scope="world"]:is([data-part="soft"], [data-part="light"])';

/** A world slot's zoom by `zoom` about the focal point (the slot's own origin is 50% 46%). */
function zoomAboutFocus(zoom: number, geometry: PortalGeometry): string {
  const dy = geometry.focus.y - WORLD_ORIGIN_Y * geometry.h;
  return `translate(0px, ${px(dy)}) scale(${num(zoom)}) translate(0px, ${px(-dy)})`;
}

/**
 * Phase B, shared by every Open Sky portal. The iris covers the window, so
 * the live world under it is the destination: the lens, the veil and the
 * blurred world give way to it at once, and the world finishes the lens's
 * settle (`zoom` over `settleMs` from phase B's start, the iris's own
 * curve). The rim, glow, rays and card keep their phase-A curves. The strip
 * mirror gives way to the live bar; the new regions rise.
 */
export function revealLayers(
  scene: IrisScene,
  ctx: PortalContext,
  settle: {
    settleMs: number;
    zoom: (t: number) => number;
    rise: number;
    riseScale: number;
    revealMs: number;
    easing: string;
    stagger: { nav: number; stage: number; context: number };
  },
): LayerAnimation[] {
  const parts = regionParts(ctx);
  const rise = (elements: HTMLElement[], delay: number): LayerAnimation[] =>
    elements.map((element) => ({
      element,
      keyframes: [
        { opacity: 0, transform: `translateY(${px(settle.rise * scene.geometry.ky)}) scale(${settle.riseScale})` },
        { opacity: 1, transform: "translateY(0) scale(1)" },
      ],
      timing: { delay, duration: settle.revealMs, easing: settle.easing, fill: "both" },
    }));
  const world: LayerAnimation =
    settle.settleMs > 1
      ? sampled(ctx.world.slotB(), 0, settle.settleMs, (t) => ({
          opacity: 1,
          transform: zoomAboutFocus(settle.zoom(t), scene.geometry),
        }))
      : { element: ctx.world.slotB(), keyframes: [{ opacity: 1 }, { opacity: 1 }], timing: { duration: 1, fill: "both" } };
  const cover = [scene.blurA, scene.veil, scene.lensFrame, scene.strip].filter(
    (layer): layer is HTMLDivElement => layer !== null,
  );
  // The lens showed the plain world: the slot's tilt-shift copy and light come in with the sheets.
  const overlays = [...ctx.world.slotB().querySelectorAll(SLOT_OVERLAYS)].map(
    (element): LayerAnimation => ({
      element,
      keyframes: [{ opacity: 0 }, { opacity: 1 }],
      timing: { duration: settle.revealMs, easing: "linear", fill: "both" },
    }),
  );
  return [
    ...rise(parts.nav, settle.stagger.nav),
    ...rise(parts.stage, settle.stagger.stage),
    ...rise(parts.context, settle.stagger.context),
    world,
    ...overlays,
    hidden(ctx.world.slotA()),
    ...cover.map(hidden),
  ];
}

/** Runs a phase's layers with one start time and resolves when `until` (a layer) finishes. */
export async function runPhase(layers: LayerAnimation[], phases: Choreography[], until?: Element): Promise<void> {
  const scene = choreograph(layers, { hold: true });
  phases.push(scene);
  if (until === undefined) {
    await scene.finished;
    return;
  }
  const index = layers.findIndex((layer) => layer.element === until);
  await (index >= 0 ? scene.animations[index].finished : scene.finished);
}

export function disposeScene(scene: IrisScene, phases: Choreography[]): void {
  for (const phase of phases) phase.cancel();
  for (const layer of scene.layers) layer.remove();
  scene.marker.remove();
}

/** What a preparation the engine dropped while it baked returns: it built nothing, so it runs nothing. */
export const ABANDONED: PreparedPortal = {
  cover: () => Promise.resolve(),
  reveal: () => Promise.resolve(),
  dispose: () => undefined,
};

/**
 * A prepared iris portal. The scene and its phase-A keyframes are built at
 * Prepare, and the strip mirror is copied then and watched: Commit only
 * reads the world's paused drift, copies the bar again if it changed, lets
 * the mirror's moved windows glide, and starts the animations. Phase B
 * learns how far phase A ran (a late arrival reveals after `revealAt`).
 */
export function preparedIris(
  req: PortalRequest,
  ctx: PortalContext,
  scene: IrisScene,
  phaseA: LayerAnimation[],
  phaseB: (elapsed: number) => LayerAnimation[],
  onCover?: (phaseA: Choreography) => void,
): PreparedPortal {
  const phases: Choreography[] = [];
  const strip = scene.strip;
  let changed = false;
  const observer = new MutationObserver(() => {
    changed = true;
    observer.disconnect();
  });
  if (strip !== null) {
    strip.append(mirrorClone(ctx.regions.chrome, req.arrivalKey));
    syncSwitcherScroll(ctx.regions.chrome, strip);
    observer.observe(ctx.regions.chrome, { subtree: true, childList: true, attributes: true, characterData: true });
  }
  return {
    cover: () => {
      observer.disconnect();
      const drift = worldDrift(ctx);
      for (const box of scene.drifts) box.style.transform = drift;
      if (strip !== null && changed) {
        strip.replaceChildren(mirrorClone(ctx.regions.chrome, req.arrivalKey));
        syncSwitcherScroll(ctx.regions.chrome, strip);
      }
      const glides = strip === null ? [] : mirrorFollows(ctx.regions.chrome, strip);
      const covered = runPhase([...phaseA, ...glides], phases, scene.marker);
      onCover?.(phases[phases.length - 1]);
      return covered;
    },
    reveal: () => {
      // The lens runs to the iris's completion, so its time is phase A's up to there.
      const time = phases[0]?.animations[phaseA.findIndex((layer) => layer.element === scene.lens)]?.currentTime;
      return runPhase(phaseB(typeof time === "number" ? time : 0), phases);
    },
    dispose: () => {
      observer.disconnect();
      disposeScene(scene, phases);
    },
  };
}

export const spacePortal: PortalDirector = {
  ...SKY_TIMING,
  async prepare(req: PortalRequest, ctx: PortalContext): Promise<PreparedPortal> {
    const textures = await sceneTextures(req, ctx, { full: true });
    if (!ctx.root.isConnected) return ABANDONED;
    const scene = await buildIrisScene(req, ctx, textures, { full: true });
    return preparedIris(req, ctx, scene, fullPhaseA(scene, ctx), (elapsed) => fullPhaseB(scene, ctx, elapsed));
  },
};

/** Phase B of the full portal (exported for the phase tests); `elapsed` is phase A's time at the reveal. */
export function fullPhaseB(scene: IrisScene, ctx: PortalContext, elapsed: number = SKY_TIMING.revealAt): LayerAnimation[] {
  return revealLayers(scene, ctx, {
    settleMs: Math.max(0, IRIS_END_MS - elapsed),
    zoom: (t) => destinationZoom(irisQ(elapsed + t)),
    rise: 26,
    riseScale: 0.985,
    revealMs: REGION_REVEAL_MS,
    easing: SPRING_SOFT,
    stagger: REGION_STAGGER_MS,
  });
}
