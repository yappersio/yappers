// Night Transit layers (design-system 4.2, 5.3.3, 5.3.4), built as plain DOM
// so the world behind the shell, the small place boxes and the portal share
// one pipeline:
//
// - The bake queue: every picture (the artworks' masters, a place's region at
//   a size, the glass and portal copies, the ring and streak textures) is
//   painted at idle, one piece per idle callback, into the TextureCache, so
//   nothing paints in an input, resize or transition frame (T1); while a
//   portal flies only its own pieces run. A view shows a cached texture
//   through a `bitmaprenderer` canvas.
// - The views: a world (the mockup's `.world > .place`: the art canvas that
//   drifts, its life, and the baked glass under the panels) and a box (a
//   region cropped to its visible box, with its beacons and trails).
// - The loops (drift, beacons, trails, the route bar's halo and trains) and
//   the one-shot motifs as WAAPI animations on transform and opacity.
// - The ring flight's textures.
//
// Raw colours and durations are allowed in this module (plan 6.6).

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import type { AmbientMode } from "../../../ui/motion/ambientPolicy";
import { derivePlace, placeKey } from "../../../ui/art/placeModel";
import { mulberry32 } from "../../../ui/art/seed";
import { portalStore } from "../../../ui/portal/portalStore";
import { textureKey, textures } from "../../../ui/portal/textureCache";
import { currentWorldTarget, worldDpr } from "../../../ui/portal/worldBakeQueue";
import { releaseBakeSurface } from "../../../ui/portal/bakeSurfaceScope";
import {
  ARTWORK_LIFE,
  LIFE_COLORS,
  MASTER,
  paintArtworkRegion,
  paintDrawnRegion,
  paintLightsMaster,
  paintLiteMaster,
  placeBox,
  type Framing,
  type PlaceLife,
  type RegionSpec,
  type Trail,
} from "../art/renderPlace";
import { NIGHT_EASE, NIGHT_LOOPS, SAMPLES, lerp } from "./curves";
import { syncAnatomy } from "../../../ui/anatomy";

/** Every texture of the pack is keyed under its one look (released on an experience switch). */
const LOOK = "night-dark";

/**
 * The least opacity that still paints (one step of 8-bit alpha, 1/255). An
 * element under it paints nothing, so it is neither rastered ahead nor taken
 * by the compositor ("no visible change") and its animation runs on the main
 * thread: no keyframe of the pack starts below it, and portal layers are
 * pre-painted at it.
 */
export const OPACITY_FLOOR = 0.004;

/** The root zoom (design-system 8.8): the pack's own rectangles are divided by it. */
export function rootZoom(): number {
  const zoom = Number.parseFloat(document.documentElement.style.zoom);
  return Number.isFinite(zoom) && zoom > 0 ? zoom : 1;
}

// ---------------------------------------------------------------------------
// The bake queue.

/** A queued piece of art runs in an idle callback, or after this long when the page never idles. */
const IDLE_TIMEOUT_MS = 250;

interface Job {
  key: string;
  run: () => Promise<ImageBitmap | null>;
  waiters: ((key: string | null) => void)[];
  /** A picture about to show (a portal's Prepare): it runs even while a portal flies. */
  soon: boolean;
  worldGroup?: string;
  current?: () => boolean;
}

const queue: Job[] = [];
let scheduled = false;
let running = false;

/** A portal is on screen (Commit to Settle): its frames get the main thread. */
function flying(): boolean {
  const phase = portalStore.getState().phase;
  return phase === "cover" || phase === "hold" || phase === "reveal" || phase === "settle";
}

let landing: (() => void) | null = null;

/** Resumes the queue once the portal on screen has landed. */
function resumeAfterLanding(): void {
  if (landing !== null) return;
  landing = portalStore.subscribe(() => {
    if (flying()) return;
    landing?.();
    landing = null;
    schedule();
  });
}

function schedule(): void {
  if (scheduled || queue.length === 0) return;
  scheduled = true;
  window.requestIdleCallback(
    () => {
      scheduled = false;
      // While a portal flies only its own pieces run; the rest waits for Settle.
      const index = flying() ? queue.findIndex((candidate) => candidate.soon) : 0;
      if (index < 0) {
        resumeAfterLanding();
        return;
      }
      const [job] = queue.splice(index, 1);
      running = true;
      void job
        .run()
        .then(
          (bitmap) => {
            if (bitmap !== null && job.current?.() === false) {
              bitmap.close();
              bitmap = null;
            }
            if (bitmap !== null) textures.put(job.key, bitmap, { worldGroup: job.worldGroup });
            for (const waiter of job.waiters) waiter(bitmap === null ? null : job.key);
          },
          () => {
            for (const waiter of job.waiters) waiter(null);
          },
        )
        .finally(() => {
          running = false;
          if (queue.length > 0) schedule();
          else window.requestIdleCallback(releaseMastersWhenDrained);
        });
    },
    { timeout: IDLE_TIMEOUT_MS },
  );
}

/**
 * The artworks' masters (37.6 MB at 2048 px) serve only while pictures are
 * being painted: once the queue has stayed drained for an idle callback (the
 * waiters' follow-up pieces are queued by then) they go, and the next new
 * size repaints them at idle.
 */
function releaseMastersWhenDrained(): void {
  if (queue.length > 0 || scheduled || running) return;
  for (const id of ["tokyo", "istanbul"] as const) {
    for (const kind of ["lite", "lights"] as const) textures.release(masterKey(id, kind));
  }
}

/**
 * The texture `key`: at once when cached, else painted by `run` in an idle
 * callback of its own (`soon` puts it at the front: a picture about to show).
 */
function requestTexture(
  key: string,
  run: () => Promise<ImageBitmap | null>,
  soon: boolean,
  worldGroup?: string,
  current?: () => boolean,
): Promise<string | null> {
  if (current?.() === false) return Promise.resolve(null);
  if (textures.get(key) !== null) return Promise.resolve(key);
  return new Promise((resolve) => {
    const waiting = queue.find((job) => job.key === key);
    if (waiting !== undefined) {
      waiting.waiters.push(resolve);
      if (soon) {
        waiting.soon = true;
        queue.splice(queue.indexOf(waiting), 1);
        queue.unshift(waiting);
      }
    } else {
      const job: Job = { key, run, waiters: [resolve], soon, worldGroup, current };
      if (soon) queue.unshift(job);
      else queue.push(job);
    }
    schedule();
  });
}

function masterKey(id: "tokyo" | "istanbul", kind: "lite" | "lights"): string {
  return textureKey({ look: LOOK, kind: `night-master-${kind}`, placeKey: `artwork:${id}`, width: MASTER.w, height: MASTER.h, dpr: 1 });
}

function master(id: "tokyo" | "istanbul", kind: "lite" | "lights", soon: boolean): Promise<string | null> {
  return requestTexture(masterKey(id, kind), () => (kind === "lite" ? paintLiteMaster(id) : paintLightsMaster(id)), soon);
}

/** What a place picture is: a world (the art canvas that drifts) or a box cropped to its visible region. */
export type PictureKind = "world" | "box";

export interface PlaceRequest {
  place: PlaceRef;
  kind: PictureKind;
  /** The box's CSS size (a world's box is the window). */
  w: number;
  h: number;
  dpr: number;
  framing: Framing;
  /** The base grade and the lamp only (portholes, the portal's ghosts). */
  lite: boolean;
}

/**
 * The pixel ratio a request is painted at: an artwork is painted from its
 * 2048 px masters, so its art is never painted wider than a master (a larger
 * bitmap would only hold the same pixels upscaled); the compositor scales the
 * rest. Drawn places are vector and keep the window's ratio.
 */
export function paintDpr(request: PlaceRequest): number {
  const dpr = request.kind === "world" ? worldDpr(request.dpr) : request.dpr;
  if (request.place.kind !== "artwork") return dpr;
  const art = placeBox(request.w, request.h, request.framing);
  return Math.min(dpr, MASTER.w / art.width);
}

/** The region a request paints: a world's whole art canvas, or a box with the art placed in it. */
export function regionOf(request: PlaceRequest): RegionSpec {
  const art = placeBox(request.w, request.h, request.framing);
  const dpr = paintDpr(request);
  return request.kind === "world"
    ? { w: art.width, h: art.height, art: { left: 0, top: 0, width: art.width, height: art.height }, dpr }
    : { w: request.w, h: request.h, art, dpr };
}

export function placeTextureKey(request: PlaceRequest): string {
  const region = regionOf(request);
  const { fx, fy, zoom } = request.framing;
  return textureKey({
    look: LOOK,
    kind: `night-${request.kind}${request.lite ? "-lite" : ""}`,
    placeKey: request.kind === "world" ? placeKey(request.place) : `${placeKey(request.place)}|${fx},${fy},${zoom}`,
    width: Math.round(region.w * region.dpr),
    height: Math.round(region.h * region.dpr),
    dpr: Math.round(region.dpr * 1000) / 1000,
  });
}

async function paintRequest(request: PlaceRequest): Promise<ImageBitmap | null> {
  const region = regionOf(request);
  const { place } = request;
  let canvas: HTMLCanvasElement | null = null;
  try {
    if (place.kind === "generated") {
      canvas = await paintDrawnRegion(derivePlace(place), request.lite, region);
    } else {
      const lite = textures.get(masterKey(place.id, "lite"));
      const lights = request.lite ? null : textures.get(masterKey(place.id, "lights"));
      if (lite === null || (!request.lite && lights === null)) return null;
      canvas = paintArtworkRegion(place.id, { lite, lights }, region);
    }
    return await createImageBitmap(canvas);
  } finally {
    if (canvas !== null) releaseBakeSurface(canvas);
  }
}

/** A world result is stale after its look or normalized viewport moved on. Box/thumbnail policy is separate. */
function requestCurrent(request: PlaceRequest): boolean {
  if (request.kind !== "world") return true;
  const now = currentWorldTarget();
  const zoom = rootZoom();
  return now.look === LOOK && request.w === now.width / zoom && request.h === now.height / zoom &&
    paintDpr(request) === paintDpr({ ...request, dpr: now.dpr });
}

function worldGroupFor(request: PlaceRequest): string | undefined {
  return request.kind === "world" ? placeTextureKey({ ...request, lite: false }) : undefined;
}

/**
 * The picture of a place, baked at idle into the TextureCache; resolves with
 * its key (null when it could not be painted). An artwork's masters are
 * baked first, each in its own idle callback.
 */
export async function requestPlace(request: PlaceRequest, soon = false): Promise<string | null> {
  const key = placeTextureKey(request);
  if (textures.get(key) !== null) return key;
  const { place } = request;
  for (let attempt = 0; attempt < 2; attempt += 1) {
    if (place.kind === "artwork") {
      const needs = [master(place.id, "lite", soon), ...(request.lite ? [] : [master(place.id, "lights", soon)])];
      if ((await Promise.all(needs)).includes(null)) return null;
    }
    const painted = await requestTexture(key, () => paintRequest(request), soon, worldGroupFor(request), () => requestCurrent(request));
    if (painted !== null) return painted;
  }
  return null;
}

/** A texture derived from another (the glass and the portal's copies), at `scale` of its size, through `filter`. */
function requestDerived(
  source: string, kind: string, scale: number, filter: string, soon: boolean,
  worldGroup?: string, current?: () => boolean,
): Promise<string | null> {
  const key = `${source}|${kind}`;
  const unpinSource = textures.pin(source);
  const unpinOutput = textures.pin(key);
  return requestTexture(
    key,
    async () => {
      const bitmap = textures.get(source);
      if (bitmap === null) return null;
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(bitmap.width * scale));
      canvas.height = Math.max(1, Math.round(bitmap.height * scale));
      try {
        const ctx = canvas.getContext("2d");
        if (ctx === null) return null;
        ctx.filter = filter;
        ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
        return await createImageBitmap(canvas);
      } finally {
        releaseBakeSurface(canvas);
      }
    },
    soon,
    worldGroup,
    current,
  ).finally(() => {
    unpinSource();
    unpinOutput();
  });
}

/** The glass copies (T2): 1/8 size, the mockup's glass blur and saturation (nav and peers 18 px, 1.3; stage 32 px, 1.2). */
export type GlassDepth = "soft" | "deep";

const GLASS_SCALE = 1 / 8;
const GLASS_FILTER: Readonly<Record<GlassDepth, (dpr: number) => string>> = {
  soft: (dpr) => `blur(${((18 * dpr) / 8).toFixed(2)}px) saturate(1.3)`,
  deep: (dpr) => `blur(${((32 * dpr) / 8).toFixed(2)}px) saturate(1.2)`,
};

export function requestGlass(
  worldKey: string, depth: GlassDepth, dpr: number, soon = false,
  worldGroup?: string, current?: () => boolean,
): Promise<string | null> {
  return requestDerived(worldKey, `glass-${depth}`, GLASS_SCALE, GLASS_FILTER[depth](dpr), soon, worldGroup, current);
}

/** The portal's blurred copy of the world it leaves (4.5 px, half size). */
export function requestWorldBlur(worldKey: string, dpr: number, soon = false, request?: PlaceRequest): Promise<string | null> {
  const sourceDpr = request === undefined ? worldDpr(dpr) : paintDpr(request);
  return requestDerived(
    worldKey, "portal-blur", 0.5, `blur(${((4.5 * sourceDpr) / 2).toFixed(2)}px)`, soon,
    request === undefined ? undefined : worldGroupFor(request),
    request === undefined ? undefined : () => requestCurrent(request),
  );
}

/** The mockup's two zoom ghosts (1.07x at .32 and 1.15x at .2) relative to each other. */
const GHOST_RATIO = 1.15 / 1.07;
const GHOST_SECOND = 0.2 / 0.32;

/**
 * The portal's zoom ghosts at half size in one texture: the lite world, and
 * the second ghost screened over it at its relative scale about `center`
 * (the ring's resting centre in the art's own CSS px). The layer then scales
 * the pair by 1.07 about the ring, so one blend surface carries both.
 */
export async function requestWorldGhost(
  request: PlaceRequest,
  center: readonly [number, number],
  soon = false,
): Promise<string | null> {
  const lite = await requestPlace({ ...request, lite: true }, soon);
  if (lite === null) return null;
  const dpr = paintDpr(request);
  const [cx, cy] = center.map((value) => Math.round(value * dpr));
  const key = `${lite}|portal-ghost|${cx},${cy}`;
  const unpinLite = textures.pin(lite);
  const unpinGhost = textures.pin(key);
  try {
  return await requestTexture(
    key,
    async () => {
      const bitmap = textures.get(lite);
      if (bitmap === null) return null;
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(bitmap.width / 2));
      canvas.height = Math.max(1, Math.round(bitmap.height / 2));
      try {
        const ctx = canvas.getContext("2d");
        if (ctx === null) return null;
        ctx.scale(0.5, 0.5);
        ctx.drawImage(bitmap, 0, 0);
        ctx.globalCompositeOperation = "screen";
        ctx.globalAlpha = GHOST_SECOND;
        ctx.translate(cx, cy);
        ctx.scale(GHOST_RATIO, GHOST_RATIO);
        ctx.translate(-cx, -cy);
        ctx.drawImage(bitmap, 0, 0);
        return await createImageBitmap(canvas);
      } finally {
        releaseBakeSurface(canvas);
      }
    },
    soon,
    worldGroupFor(request),
    () => requestCurrent(request),
  );
  } finally {
    // The full-size lite world served only this copy; a borrowed input is never closed directly.
    textures.release(lite);
    unpinLite();
    unpinGhost();
  }
}

/** Shows a cached texture in a canvas through `bitmaprenderer` (one copy, no redraw); false when it is not cached. */
const paintGeneration = new WeakMap<HTMLCanvasElement, number>();

function clearTextureCanvas(canvas: HTMLCanvasElement): void {
  paintGeneration.set(canvas, (paintGeneration.get(canvas) ?? 0) + 1);
  canvas.width = 0;
  canvas.height = 0;
}

export async function showTexture(canvas: HTMLCanvasElement, key: string, current: () => boolean = () => true): Promise<boolean> {
  const generation = (paintGeneration.get(canvas) ?? 0) + 1;
  paintGeneration.set(canvas, generation);
  const bitmap = await textures.cloneForRenderer(key);
  if (bitmap === null) return false;
  if (paintGeneration.get(canvas) !== generation || !current()) {
    bitmap.close();
    return false;
  }
  let transferred = false;
  try {
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    const context = canvas.getContext("bitmaprenderer");
    if (context === null) return false;
    context.transferFromImageBitmap(bitmap);
    transferred = true;
    return true;
  } finally {
    if (!transferred) bitmap.close();
  }
}

// ---------------------------------------------------------------------------
// Views.

export interface PlaceView {
  readonly key: string;
  readonly request: PlaceRequest;
  /** The clipping box (`.place`). */
  readonly root: HTMLElement;
  /** The art canvas box (`.place__cv`): a world's drifts (with its glass copies); a box's holds its life. */
  readonly art: HTMLElement;
  /** A world's glass copies (the art of each glass wrapper), drifting with it. */
  readonly glass: readonly HTMLElement[];
  readonly beacons: readonly HTMLElement[];
  readonly trails: readonly { element: HTMLElement; trail: Trail }[];
  /** Resolves once the picture shows (false when it could not be painted). */
  readonly ready: Promise<boolean>;
}

function lifeOf(place: PlaceRef): PlaceLife | null {
  return place.kind === "artwork" ? ARTWORK_LIFE[place.id] : null;
}

function quad(trail: Trail, t: number, w: number, h: number): { x: number; y: number } {
  const u = 1 - t;
  const x = u * u * trail.from[0] + 2 * u * t * trail.control[0] + t * t * trail.to[0];
  const y = u * u * trail.from[1] + 2 * u * t * trail.control[1] + t * t * trail.to[1];
  return { x: (x / 100) * w, y: (y / 56) * h };
}

function trailLength(trail: Trail, w: number, h: number): number {
  let length = 0;
  let last = quad(trail, 0, w, h);
  for (let step = 1; step <= 32; step += 1) {
    const next = quad(trail, step / 32, w, h);
    length += Math.hypot(next.x - last.x, next.y - last.y);
    last = next;
  }
  return length;
}

function part(doc: Document, tag: string, scope: string, name: string, style: Partial<CSSStyleDeclaration>): HTMLElement {
  const element = doc.createElement(tag);
  element.dataset.scope = scope;
  element.dataset.part = name;
  syncAnatomy(element);
  Object.assign(element.style, style);
  return element;
}

const views = new WeakMap<HTMLElement, PlaceView>();
const viewPins = new WeakMap<PlaceView, () => void>();
const viewGeneration = new WeakMap<PlaceView, number>();

export function placeViewGeneration(view: PlaceView): number {
  return viewGeneration.get(view) ?? 0;
}

/** A portal that reuses a view takes it from an older local crossfade, even for the same key. */
export function claimPlaceView(view: PlaceView): number {
  const generation = placeViewGeneration(view) + 1;
  viewGeneration.set(view, generation);
  return generation;
}

/** The view a slot or box holds, when `buildPlace` filled it. */
export function placeViewIn(container: HTMLElement): PlaceView | null {
  return views.get(container) ?? null;
}

/** The drift's resting pose (and its static frame): a world's art always starts and rests here. */
export const DRIFT_REST = "scale(1.02)";

export interface BuildOptions {
  /** Bake it at the front of the queue (a picture about to show). */
  soon?: boolean;
  /** A world's glass copies (not in the portal's lens). */
  glass?: boolean;
  /** The place's beacons and trails (not in the portal's lens, whose scale would raster them huge). */
  life?: boolean;
}

/**
 * Builds a place into `container` (replacing what it held). A world's art
 * rests at the drift's rest pose and, behind the shell, carries the baked
 * glass (the glass wrappers are clipped to the panels by the skin); a box
 * shows its region. Nothing paints here: the picture comes from the bake queue.
 */
export function buildPlace(container: HTMLElement, request: PlaceRequest, options: BuildOptions = {}): PlaceView {
  const soon = options.soon === true;
  const doc = container.ownerDocument;
  const region = regionOf(request);
  const world = request.kind === "world";
  const art = placeBox(request.w, request.h, request.framing);
  const root = part(doc, "div", "night-place", "root", {
    position: "absolute",
    inset: "0",
    overflow: "hidden",
    background: LIFE_COLORS.placeBackground,
    borderRadius: "inherit",
  });
  root.setAttribute("aria-hidden", "true");
  const artBox = part(doc, "div", "night-place", "art", {
    position: "absolute",
    left: `${art.left}px`,
    top: `${art.top}px`,
    width: `${art.width}px`,
    height: `${art.height}px`,
    transformOrigin: "50% 40%",
    transform: world ? DRIFT_REST : "none",
  });
  const canvas = part(doc, "canvas", "night-place", "canvas", {
    position: "absolute",
    display: "block",
    maxWidth: "none",
    left: world ? "0" : `${-art.left}px`,
    top: world ? "0" : `${-art.top}px`,
    width: `${region.w}px`,
    height: `${region.h}px`,
  }) as HTMLCanvasElement;
  artBox.append(canvas);

  const beacons: HTMLElement[] = [];
  const trails: { element: HTMLElement; trail: Trail }[] = [];
  const life = request.lite || options.life === false ? null : lifeOf(request.place);
  if (life !== null) {
    for (const trail of life.trails) {
      const length = (trail.len / 100) * trailLength(trail, art.width, art.height);
      const thickness = Math.max(1, (trail.width / 56) * art.height);
      const element = part(doc, "i", "night-place", "trail", {
        position: "absolute",
        left: "0",
        top: "0",
        width: `${length}px`,
        height: `${thickness}px`,
        marginTop: `${-thickness / 2}px`,
        borderRadius: `${thickness}px`,
        background: trail.color,
        boxShadow: LIFE_COLORS.trailGlow,
        opacity: String(OPACITY_FLOOR),
        transformOrigin: "0 50%",
      });
      artBox.append(element);
      trails.push({ element, trail });
    }
    for (const [x, y] of life.beacons) {
      // A beacon outside the visible box would blink unseen (and off the compositor).
      const bx = art.left + (x / 100) * art.width;
      const by = art.top + (y / 100) * art.height;
      if (bx < 0 || by < 0 || bx > request.w || by > request.h) continue;
      const element = part(doc, "i", "night-place", "beacon", {
        position: "absolute",
        left: `${x}%`,
        top: `${y}%`,
        width: "5px",
        height: "5px",
        margin: "-2.5px 0 0 -2.5px",
        borderRadius: "50%",
        background: LIFE_COLORS.beacon,
        boxShadow: LIFE_COLORS.beaconGlow,
      });
      artBox.append(element);
      beacons.push(element);
    }
  }
  root.append(artBox);

  const glass: HTMLElement[] = [];
  const glassCanvases: [GlassDepth, HTMLCanvasElement][] = [];
  const children: HTMLElement[] = [root];
  if (world && options.glass !== false) {
    for (const depth of ["soft", "deep"] as const) {
      const wrapper = part(doc, "div", "night-glass", "wrapper", { position: "absolute", inset: "0", pointerEvents: "none" });
      wrapper.dataset.depth = depth;
      wrapper.setAttribute("aria-hidden", "true");
      const glassArt = part(doc, "div", "night-glass", "art", {
        position: "absolute",
        left: `${art.left}px`,
        top: `${art.top}px`,
        width: `${art.width}px`,
        height: `${art.height}px`,
        transformOrigin: "50% 40%",
        transform: DRIFT_REST,
      });
      const glassCanvas = part(doc, "canvas", "night-glass", "canvas", {
        position: "absolute",
        display: "block",
        maxWidth: "none",
        inset: "0",
        width: "100%",
        height: "100%",
      }) as HTMLCanvasElement;
      glassArt.append(glassCanvas);
      wrapper.append(glassArt);
      children.push(wrapper);
      glass.push(glassArt);
      glassCanvases.push([depth, glassCanvas]);
    }
  }
  clearPlace(container);
  container.replaceChildren(...children);

  const current = () => views.get(container) === view;
  const key = placeTextureKey(request);
  const unpins = world ? [textures.pin(key), ...glassCanvases.map(([depth]) => textures.pin(`${key}|glass-${depth}`))] : [];
  const ready = requestPlace(request, soon).then(async (key) => {
    if (key === null || !current()) return false;
    const shown = await showTexture(canvas, key, current);
    if (!current()) return false;
    for (const [depth, glassCanvas] of glassCanvases) {
      void requestGlass(key, depth, paintDpr(request), soon, worldGroupFor(request), () => requestCurrent(request)).then((glassKey) => {
        if (glassKey !== null && current()) void showTexture(glassCanvas, glassKey, current);
      });
    }
    return shown;
  });
  ready.catch(() => false);
  const view: PlaceView = { key: placeTextureKey(request), request, root, art: artBox, glass, beacons, trails, ready };
  views.set(container, view);
  viewPins.set(view, () => { for (const unpin of unpins) unpin(); });
  return view;
}

/** Empties a container `buildPlace` filled. */
export function clearPlace(container: HTMLElement, expected?: PlaceView): void {
  const view = views.get(container);
  if (expected !== undefined && view !== expected) return;
  views.delete(container);
  if (view !== undefined) {
    viewPins.get(view)?.();
    viewPins.delete(view);
  }
  for (const animation of container.getAnimations({ subtree: true })) animation.cancel();
  for (const canvas of container.querySelectorAll<HTMLCanvasElement>("canvas")) clearTextureCanvas(canvas);
  container.replaceChildren();
}

// ---------------------------------------------------------------------------
// Ambient loops (5.4): drift (`drift`), beacons (`beacon`), trails (`transient`).

/** The drift (48 s, alternate): a world's art and its glass copies, phase-locked. */
export function driftAnimations(elements: readonly Element[]): Animation[] {
  return elements.map((element) =>
    element.animate([{ transform: DRIFT_REST }, { transform: "scale(1.075) translate3d(-1%, -0.5%, 0)" }], {
      duration: NIGHT_LOOPS.drift,
      direction: "alternate",
      iterations: Infinity,
      easing: "ease-in-out",
    }),
  );
}

/** The mockup's `beacon` keyframes (1, .12, 1 with ease-in-out on each half). */
function blink(offsetDim: number, offsetBack: number): Keyframe[] {
  return [
    { opacity: 1, offset: 0, easing: "ease-in-out" },
    { opacity: 0.12, offset: offsetDim, easing: "ease-in-out" },
    { opacity: 1, offset: offsetBack },
    ...(offsetBack < 1 ? [{ opacity: 1, offset: 1 }] : []),
  ];
}

export function beaconAnimations(beacons: readonly HTMLElement[], mode: "run" | "slow"): Animation[] {
  const slow = NIGHT_LOOPS.beacon / NIGHT_LOOPS.beaconSlow;
  return beacons.map((beacon, index) =>
    beacon.animate(mode === "run" ? blink(0.5, 1) : blink(slow / 2, slow), {
      duration: mode === "run" ? NIGHT_LOOPS.beacon : NIGHT_LOOPS.beaconSlow,
      delay: index * NIGHT_LOOPS.beaconStagger,
      iterations: Infinity,
      easing: "linear",
      fill: "backwards",
    }),
  );
}

/**
 * A trail's run: the dash's head goes from `-len` to 150 along the 100-long
 * path (the mockup's dash offset from `len` to -150), visible while it is on
 * the path; sampled into transform keyframes.
 */
export function trailAnimation(element: HTMLElement, trail: Trail, width: number, height: number): Animation {
  const frames: Keyframe[] = [];
  for (let index = 0; index < SAMPLES; index += 1) {
    const offset = index / (SAMPLES - 1);
    const s = lerp(-trail.len, 150, offset);
    const t = Math.min(1, Math.max(0, s / 100));
    const at = quad(trail, t, width, height);
    const ahead = quad(trail, Math.min(1, t + 0.01), width, height);
    const behind = quad(trail, Math.max(0, t - 0.01), width, height);
    const angle = Math.atan2(ahead.y - behind.y, ahead.x - behind.x);
    frames.push({
      offset,
      transform: `translate(${at.x.toFixed(1)}px, ${at.y.toFixed(1)}px) rotate(${angle.toFixed(4)}rad) translateX(-100%)`,
      opacity: s >= 0 && s <= 100 ? 1 : OPACITY_FLOOR,
    });
  }
  return element.animate(frames, {
    duration: trail.dur * 1_000,
    delay: trail.delay * 1_000,
    iterations: Infinity,
    easing: "linear",
    fill: "backwards",
  });
}

/** Every loop of a view that runs in `modes` (the policy pauses them in place); only a world drifts. */
export function placeLoops(
  view: PlaceView,
  modes: { drift: AmbientMode; beacon: AmbientMode; transient: AmbientMode },
): Animation[] {
  const animations: Animation[] = [];
  if (view.request.kind === "world" && modes.drift === "run") animations.push(...driftAnimations([view.art, ...view.glass]));
  if (modes.beacon === "run" || modes.beacon === "slow") animations.push(...beaconAnimations(view.beacons, modes.beacon));
  const art = placeBox(view.request.w, view.request.h, view.request.framing);
  for (const { element, trail } of view.trails) {
    element.style.display = modes.transient === "run" ? "" : "none";
    if (modes.transient === "run") animations.push(trailAnimation(element, trail, art.width, art.height));
  }
  return animations;
}

// ---------------------------------------------------------------------------
// Route bar loops (the mockup's `.stn__halo` and `.seg::after`), decor loops of 5.4.

/** The active station's conic halo turning (3.6 s). */
export function haloAnimation(halo: Element): Animation {
  return halo.animate([{ transform: "rotate(0deg)" }, { transform: "rotate(360deg)" }], {
    duration: NIGHT_LOOPS.halo,
    iterations: Infinity,
    easing: "linear",
  });
}

/** The little train crossing a segment between two stations (9 s, staggered by the segment's index). */
export function segTrainAnimation(train: Element, index: number): Animation {
  return train.animate(
    [
      { offset: 0, transform: "translateX(-6px)", opacity: OPACITY_FLOOR },
      { offset: 0.015, transform: "translateX(-4.07px)", opacity: 1 },
      { offset: 0.07, transform: "translateX(15px)", opacity: 1 },
      { offset: 0.085, transform: "translateX(15px)", opacity: OPACITY_FLOOR },
      { offset: 1, transform: "translateX(15px)", opacity: OPACITY_FLOOR },
    ],
    // Backwards fill: the first keyframe (faint, still painted) holds through the stagger's delay.
    {
      duration: NIGHT_LOOPS.segTrain,
      delay: index * NIGHT_LOOPS.segStagger,
      iterations: Infinity,
      easing: "linear",
      fill: "backwards",
    },
  );
}

// ---------------------------------------------------------------------------
// One-shot motifs (4.2 Arrival, the delivery tick): transform and opacity only.

/** A light sweeping across an arrived message group (1.2 s) and its neon edge fading (1.8 s). */
export function arrivalAnimations(sweep: Element, edge: Element): Animation[] {
  return [
    sweep.animate(
      [
        { transform: "translateX(-60%)", opacity: 1, offset: 0 },
        { opacity: 1, offset: 0.8 },
        { transform: "translateX(100%)", opacity: 0, offset: 1 },
      ],
      { duration: NIGHT_LOOPS.arrivalSweep, delay: NIGHT_LOOPS.arrivalSweepDelay, easing: NIGHT_EASE.out, fill: "both" },
    ),
    edge.animate([{ opacity: 1 }, { opacity: 0 }], {
      duration: NIGHT_LOOPS.arrivalEdge,
      delay: NIGHT_LOOPS.arrivalEdgeDelay,
      easing: "ease-out",
      fill: "both",
    }),
  ];
}

/** The train light running down the channel line to the open channel's stop (`linetrain`). */
export function railTrainAnimation(train: Element, toY: number): Animation {
  return train.animate(
    [
      { transform: "translateY(-40px)", opacity: OPACITY_FLOOR, offset: 0 },
      { opacity: 1, offset: 0.12 },
      { opacity: 1, offset: 0.88 },
      { transform: `translateY(${toY}px)`, opacity: OPACITY_FLOOR, offset: 1 },
    ],
    { duration: NIGHT_LOOPS.railTrainBase + (toY / 420) * NIGHT_LOOPS.railTrainPer420, easing: NIGHT_EASE.rail, fill: "none" },
  );
}

/** The delivery tick's flip to delivered: scale .5, 1.3, 1 (spring), with a neon flash fading. */
export function tickFlipAnimations(glyph: Element, flash: Element | null): Animation[] {
  const animations = [
    glyph.animate(
      [
        { transform: "scale(.5)", offset: 0 },
        { transform: "scale(1.3)", offset: 0.45 },
        { transform: "scale(1)", offset: 1 },
      ],
      { duration: NIGHT_LOOPS.tickFlip, easing: NIGHT_EASE.spring },
    ),
  ];
  if (flash !== null) {
    animations.push(
      flash.animate(
        [
          { opacity: OPACITY_FLOOR, offset: 0 },
          { opacity: 1, offset: 0.45 },
          { opacity: OPACITY_FLOOR, offset: 1 },
        ],
        { duration: NIGHT_LOOPS.tickFlip, easing: NIGHT_EASE.out },
      ),
    );
  }
  return animations;
}

/** The stage speaking ring's ripples (2.4 s, the second half a period behind). */
export function rippleAnimations(ripples: readonly Element[]): Animation[] {
  return ripples.map((ripple, index) =>
    ripple.animate(
      [
        { transform: "scale(1)", opacity: 0.55 },
        { transform: "scale(1.42)", opacity: 0 },
      ],
      { duration: NIGHT_LOOPS.ripple, delay: (index * NIGHT_LOOPS.ripple) / 2, iterations: Infinity, easing: NIGHT_EASE.out },
    ),
  );
}

/** The stage speaking ring's breathe: the pre-painted peak glow fading in and out (the ring's rest pose stays). */
export function breatheAnimation(glow: Element): Animation {
  return glow.animate(
    [
      { opacity: OPACITY_FLOOR, offset: 0, easing: NIGHT_EASE.breathe },
      { opacity: 1, offset: 0.5, easing: NIGHT_EASE.breathe },
      { opacity: OPACITY_FLOOR, offset: 1 },
    ],
    { duration: NIGHT_LOOPS.breathe, iterations: Infinity, easing: "linear" },
  );
}

/** A light running out along a link-map line (the mockup's `.netmap .pulse`), sampled by arc length. */
export function pulseAnimation(pulse: Element, points: readonly (readonly [number, number])[], order: number): Animation {
  const lengths = [0];
  for (let index = 1; index < points.length; index += 1) {
    const [ax, ay] = points[index - 1];
    const [bx, by] = points[index];
    lengths.push(lengths[index - 1] + Math.hypot(bx - ax, by - ay));
  }
  const total = lengths[lengths.length - 1];
  const at = (distance: number): readonly [number, number] => {
    let segment = 1;
    while (segment < lengths.length - 1 && lengths[segment] < distance) segment += 1;
    const [ax, ay] = points[segment - 1];
    const [bx, by] = points[segment];
    const span = lengths[segment] - lengths[segment - 1];
    const t = span === 0 ? 0 : (distance - lengths[segment - 1]) / span;
    return [lerp(ax, bx, t), lerp(ay, by, t)];
  };
  const frames: Keyframe[] = [];
  for (let index = 0; index < SAMPLES; index += 1) {
    const offset = index / (SAMPLES - 1);
    const [x, y] = at(offset * total);
    frames.push({
      offset,
      transform: `translate(${x.toFixed(2)}px, ${y.toFixed(2)}px)`,
      opacity: Math.max(OPACITY_FLOOR, Math.min(1, offset / 0.08, (1 - offset) / 0.08)),
    });
  }
  return pulse.animate(frames, {
    duration: NIGHT_LOOPS.pulseBase + order * NIGHT_LOOPS.pulseStep,
    delay: -order * 900,
    iterations: Infinity,
    easing: "linear",
  });
}


/** A station moving to its new place after a badge came or went (FLIP, the pack's spring). */
export function shiftAnimation(element: Element, dx: number): Animation {
  return element.animate([{ transform: `translateX(${dx.toFixed(1)}px)` }, { transform: "translateX(0)" }], {
    duration: NIGHT_LOOPS.stationShift,
    easing: NIGHT_EASE.spring,
  });
}

/** A new world fading in over the old one outside a portal (the mockup's crossfade). */
export function worldFadeAnimation(incoming: Element): Animation {
  return incoming.animate([{ opacity: OPACITY_FLOOR }, { opacity: 1 }], {
    duration: NIGHT_LOOPS.worldFade,
    easing: "linear",
    fill: "forwards",
  });
}

/**
 * The peek's circular reveal from the top centre (the mockup's `clip-path:
 * circle(0 -> 150%)` over 420 ms): a round clip scaled up while its content
 * is counter-scaled, sampled so both follow the ease-out.
 */
export function peekRevealAnimations(lens: Element, content: Element): Animation[] {
  const values: number[] = [];
  const ease = (t: number) => 1 - (1 - t) ** 3;
  for (let index = 0; index < SAMPLES; index += 1) values.push(Math.max(0.001, ease(index / (SAMPLES - 1))));
  const timing = { duration: NIGHT_LOOPS.peekReveal, easing: "linear", fill: "both" as const };
  return [
    lens.animate(
      values.map((s, index) => ({ transform: `scale(${s.toFixed(4)})`, offset: index / (SAMPLES - 1) })),
      timing,
    ),
    content.animate(
      values.map((s, index) => ({ transform: `scale(${(1 / s).toFixed(4)})`, offset: index / (SAMPLES - 1) })),
      timing,
    ),
  ];
}

/** The Home hero's lit windows twinkling: each flips on and off in two steps (4.2.1), staggered. */
export function twinkleAnimations(windows: readonly Element[]): Animation[] {
  return windows.map((element, index) =>
    element.animate(
      [
        { opacity: 1, offset: 0 },
        { opacity: 1, offset: 0.5 },
        { opacity: 0.25, offset: 0.5 },
        { opacity: 0.25, offset: 1 },
      ],
      { duration: NIGHT_LOOPS.twinkle, delay: -index * NIGHT_LOOPS.twinkleStagger, iterations: Infinity, easing: "linear" },
    ),
  );
}

// ---------------------------------------------------------------------------
// Ring flight textures (4.2 Portal; the mockup's `.ring`, `.portal__streaks`, `.portal__flash`).

/**
 * The ring in three levels of detail: each is baked at its own radius (the
 * mockup's glows and strokes keep their px widths there) and scaled by
 * `r / base`; the flight crosses from one to the next near p 0.62 and 0.78.
 */
export const RING_LODS = [
  { base: 300, res: 1 },
  { base: 600, res: 0.75 },
  { base: 1000, res: 0.5 },
] as const;

export type RingLod = (typeof RING_LODS)[number];

/** The core's outer glow reaches this far past the ring (26 px spread plus 90 px blur). */
const RING_REACH = 116;

function annulus(ctx: CanvasRenderingContext2D, c: number, inner: number, outer: number): void {
  ctx.beginPath();
  ctx.arc(c, c, outer, 0, Math.PI * 2);
  ctx.arc(c, c, Math.max(0, inner), 0, Math.PI * 2, true);
  ctx.fill("evenodd");
}

function scratch(like: HTMLCanvasElement): CanvasRenderingContext2D | null {
  const layer = like.ownerDocument.createElement("canvas");
  layer.width = like.width;
  layer.height = like.height;
  return layer.getContext("2d");
}

/** An outer box-shadow of a circle of radius `r`: the disc grown by `spread`, blurred, clipped to outside the circle. */
function outerGlow(ctx: CanvasRenderingContext2D, c: number, r: number, spread: number, blur: number, color: string): void {
  const glow = scratch(ctx.canvas);
  if (glow === null) return;
  glow.filter = blur > 0 ? `blur(${(blur / 2).toFixed(2)}px)` : "none";
  glow.fillStyle = color;
  glow.beginPath();
  glow.arc(c, c, r + spread, 0, Math.PI * 2);
  glow.fill();
  glow.filter = "none";
  glow.globalCompositeOperation = "destination-out";
  glow.fillStyle = "#000";
  glow.beginPath();
  glow.arc(c, c, r, 0, Math.PI * 2);
  glow.fill();
  ctx.drawImage(glow.canvas, 0, 0);
}

/** An inset box-shadow of a circle of radius `r`: its colour inside the circle, minus a blurred disc `spread` smaller. */
function innerGlow(ctx: CanvasRenderingContext2D, c: number, r: number, spread: number, blur: number, color: string): void {
  const inner = scratch(ctx.canvas);
  if (inner === null) return;
  inner.fillStyle = color;
  inner.beginPath();
  inner.arc(c, c, r, 0, Math.PI * 2);
  inner.fill();
  inner.globalCompositeOperation = "destination-out";
  inner.filter = blur > 0 ? `blur(${(blur / 2).toFixed(2)}px)` : "none";
  inner.fillStyle = "#000";
  inner.beginPath();
  inner.arc(c, c, Math.max(0, r - spread), 0, Math.PI * 2);
  inner.fill();
  inner.filter = "none";
  inner.globalCompositeOperation = "destination-in";
  inner.beginPath();
  inner.arc(c, c, r, 0, Math.PI * 2);
  inner.fill();
  ctx.drawImage(inner.canvas, 0, 0);
}

function sweepArc(
  ctx: CanvasRenderingContext2D,
  c: number,
  k: number,
  radius: number,
  width: number,
  from: number,
  stops: readonly (readonly [number, string])[],
  glow: string,
): void {
  const gradient = ctx.createConicGradient(-Math.PI / 2 + from, c, c);
  for (const [offset, color] of stops) gradient.addColorStop(offset, color);
  ctx.save();
  ctx.shadowColor = glow;
  ctx.shadowBlur = 8 * k;
  ctx.fillStyle = gradient;
  annulus(ctx, c, (radius - width) * k, radius * k);
  ctx.restore();
}

/** One level of the ring: `.ring__core` (seven shadows), `.ring__ab`, `.ring__ticks` and both sweeps, in one texture. */
function paintRingLod(lod: RingLod): Promise<ImageBitmap> {
  const R = lod.base;
  const k = lod.res;
  const extent = R + RING_REACH;
  const canvas = document.createElement("canvas");
  canvas.width = Math.ceil(extent * 2 * k);
  canvas.height = canvas.width;
  const ctx = canvas.getContext("2d");
  if (ctx === null) throw new Error("no 2D canvas");
  const c = canvas.width / 2;
  const r = R * k;
  // The core: outer shadows, the last listed at the bottom; then the inset ones.
  outerGlow(ctx, c, r, 26 * k, 90 * k, "rgba(69,227,255,.22)");
  outerGlow(ctx, c, r, 8 * k, 26 * k, "rgba(69,227,255,.62)");
  outerGlow(ctx, c, r, 5 * k, 0, "rgba(69,227,255,.62)");
  outerGlow(ctx, c, r, 2 * k, 0, "rgba(236,252,255,.98)");
  innerGlow(ctx, c, r, 28 * k, 110 * k, "rgba(255,120,60,.18)");
  innerGlow(ctx, c, r, 6 * k, 26 * k, "rgba(255,150,70,.55)");
  innerGlow(ctx, c, r, 2 * k, 0, "rgba(255,196,130,.75)");
  // The magenta offset ring (`--o: 3px`, translated 2, 1).
  ctx.save();
  ctx.translate(2 * k, 1 * k);
  ctx.fillStyle = "rgba(255,90,180,.45)";
  annulus(ctx, c, (R + 3) * k, (R + 4.5) * k);
  ctx.restore();
  // The tick collar: 90 ticks of .7 degrees on a band 7 to 2 px inside `r + 18`.
  ctx.save();
  ctx.globalAlpha = 0.8;
  ctx.fillStyle = "rgba(168,243,255,.85)";
  const outer = (R + 18) * k;
  for (let tick = 0; tick < 90; tick += 1) {
    const from = -Math.PI / 2 + (tick * 4 * Math.PI) / 180;
    const to = from + (0.7 * Math.PI) / 180;
    ctx.beginPath();
    ctx.arc(c, c, outer - 2 * k, from, to);
    ctx.arc(c, c, outer - 7 * k, to, from, true);
    ctx.closePath();
    ctx.fill();
  }
  ctx.restore();
  sweepArc(ctx, c, k, R + 30, 2.5, 0, [
    [0, "rgba(69,227,255,0)"],
    [0.64, "rgba(69,227,255,0)"],
    [0.86, "rgba(69,227,255,.85)"],
    [0.88, "#fff"],
    [0.884, "rgba(255,255,255,0)"],
    [1, "rgba(255,255,255,0)"],
  ], "rgba(69,227,255,.9)");
  sweepArc(ctx, c, k, R - 16, 2, Math.PI, [
    [0, "rgba(255,162,76,0)"],
    [0.7, "rgba(255,162,76,0)"],
    [0.92, "rgba(255,162,76,.9)"],
    [0.94, "#FFE3C2"],
    [0.943, "rgba(255,227,194,0)"],
    [1, "rgba(255,227,194,0)"],
  ], "rgba(255,162,76,.9)");
  return createImageBitmap(canvas);
}

export function ringLodExtent(lod: RingLod): number {
  return lod.base + RING_REACH;
}

function ringKey(lod: RingLod): string {
  const size = Math.ceil(ringLodExtent(lod) * 2 * lod.res);
  return textureKey({ look: LOOK, kind: "night-ring", placeKey: `lod-${lod.base}`, width: size, height: size, dpr: lod.res });
}

export function requestRing(lod: RingLod, soon = false): Promise<string | null> {
  return requestTexture(ringKey(lod), () => paintRingLod(lod), soon);
}

/** The streak field's radius (the longest streak ends 910 px from the centre); its texture is half size. */
export const STREAK_EXTENT = 920;
const STREAK_RES = 0.5;

const STREAK_COLORS = ["#FFB45E", "#FFB45E", "#FFD2A1", "#FF9A3C", "#FFC98A", "#A8F3FF", "#45E3FF", "#FFFFFF", "#FF8FB8"];

/** The mockup's 132 tapered light streaks (seed 7) with their warm glow, at half resolution. */
function paintStreaks(): Promise<ImageBitmap> {
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(STREAK_EXTENT * 2 * STREAK_RES);
  canvas.height = canvas.width;
  const ctx = canvas.getContext("2d");
  if (ctx === null) throw new Error("no 2D canvas");
  const r = mulberry32(7);
  ctx.translate(canvas.width / 2, canvas.height / 2);
  ctx.scale(STREAK_RES, STREAK_RES);
  ctx.shadowColor = "rgba(255,170,90,.55)";
  ctx.shadowBlur = 3 * STREAK_RES;
  for (let i = 0; i < 132; i += 1) {
    const a = r() * Math.PI * 2;
    const r0 = 150 + r() * 420;
    const len = 26 + r() ** 1.7 * 340;
    const w = 0.5 + r() * 2.1;
    const color = STREAK_COLORS[Math.floor(r() * STREAK_COLORS.length)];
    const o = 0.22 + r() * 0.7;
    const ca = Math.cos(a);
    const sa = Math.sin(a);
    const r1 = r0 + len;
    const px = -sa * w;
    const py = ca * w;
    ctx.globalAlpha = o;
    ctx.fillStyle = color;
    ctx.beginPath();
    ctx.moveTo(ca * r0, sa * r0);
    ctx.lineTo(ca * r1 + px, sa * r1 + py);
    ctx.lineTo(ca * r1 - px, sa * r1 - py);
    ctx.closePath();
    ctx.fill();
    if (r() < 0.3) {
      ctx.globalAlpha = Math.min(1, o + 0.25);
      ctx.beginPath();
      ctx.arc(ca * r1, sa * r1, w * 1.1, 0, Math.PI * 2);
      ctx.fill();
    }
  }
  return createImageBitmap(canvas);
}

export function requestStreaks(soon = false): Promise<string | null> {
  const size = Math.round(STREAK_EXTENT * 2 * STREAK_RES);
  return requestTexture(
    textureKey({ look: LOOK, kind: "night-streaks", placeKey: "seed-7", width: size, height: size, dpr: STREAK_RES }),
    paintStreaks,
    soon,
  );
}

/** Bakes the ring's levels and the streaks at idle, so a first travel never waits for them. */
export function bakePortalAtIdle(): void {
  for (const lod of RING_LODS) void requestRing(lod);
  void requestStreaks();
}

/** Full-viewport gradients are baked this small and stretched: they are smooth, so nothing is lost. */
const SMALL = 1 / 8;

/**
 * A small canvas painted once with `paint` over a `w` x `h` box (in its own
 * coordinates, scaled down), shown stretched over the box in CSS.
 */
export function smallCanvas(doc: Document, w: number, h: number, paint: (ctx: CanvasRenderingContext2D, w: number, h: number) => void): HTMLCanvasElement {
  const canvas = doc.createElement("canvas");
  canvas.width = Math.max(2, Math.ceil(w * SMALL));
  canvas.height = Math.max(2, Math.ceil(h * SMALL));
  const ctx = canvas.getContext("2d");
  if (ctx !== null) {
    ctx.scale(canvas.width / w, canvas.height / h);
    paint(ctx, w, h);
  }
  Object.assign(canvas.style, { position: "absolute", display: "block", maxWidth: "none", left: "0", top: "0", width: `${w}px`, height: `${h}px` });
  return canvas;
}

/** A circle's radial gradient over a box (CSS `radial-gradient(circle at ...)`), stops at px from the centre. */
export function paintRadial(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  cx: number,
  cy: number,
  stops: readonly (readonly [number, string])[],
): void {
  const reach = stops[stops.length - 1][0];
  const gradient = ctx.createRadialGradient(cx, cy, 0, cx, cy, reach);
  for (const [at, color] of stops) gradient.addColorStop(Math.min(1, at / reach), color);
  ctx.fillStyle = gradient;
  ctx.fillRect(0, 0, w, h);
}

/** The mockup's portal paint: the flash, the lens, the tint, the caption, the train light, the accents. */
export const PORTAL_PAINT = {
  /** `.portal__flash`: a circle at (50 %, 48 %), stops in fractions of its farthest-corner radius. */
  flash: [
    [0, "rgba(220,250,255,.9)"],
    [0.45, "rgba(69,227,255,.35)"],
    [0.75, "rgba(69,227,255,0)"],
  ],
  lensBackground: "#04060e",
  /** `.portal__view::after`: a circle at the centre, stops in fractions of its farthest-corner radius. */
  lensVignette: [
    [0.3, "rgba(4,6,14,0)"],
    [0.7, "rgba(4,6,14,.35)"],
  ],
  /** The city's dim (the mockup's brightness .7) under the tint around the ring at mid flight (r 277 px), px stops. */
  dim: "rgba(0,0,0,.3)",
  tint: [
    [291, "rgba(8,10,30,0)"],
    [706, "rgba(6,8,24,.45)"],
    [1240, "rgba(3,4,12,.82)"],
  ],
  caption: {
    /** `.portal__caption::before`: closest-side, in fractions of the backdrop's half size. */
    backdrop: [
      [0, "rgba(3,4,12,.72)"],
      [0.6, "rgba(3,4,12,.35)"],
      [1, "rgba(3,4,12,0)"],
    ],
    kicker: "rgba(255,196,138,.92)",
    kickerGlow: "0 0 12px rgba(255,162,76,.7)",
    name: "#fff",
    nameGlow: "0 0 30px rgba(69,227,255,.55), 0 4px 30px rgba(0,0,0,.6)",
    meta: "rgba(220,230,255,.86)",
    dot: "rgba(220,230,255,.5)",
    code: "#A8F3FF",
    badge: "#060912",
    badgeText: "#EEF3FF",
  },
  train: {
    background: "linear-gradient(90deg, transparent, rgba(168,243,255,.6) 40%, #fff 88%, #fff)",
    glow: "0 0 10px 2px rgba(69,227,255,.75)",
  },
  accent: {
    ring: "0 0 0 2px rgba(236,252,255,.98), 0 0 0 5px rgba(69,227,255,.62), 0 0 26px 8px rgba(69,227,255,.62), inset 0 0 0 2px rgba(255,196,130,.75), inset 0 0 26px 6px rgba(255,150,70,.55)",
    trail: "linear-gradient(90deg, rgba(69,227,255,0), rgba(168,243,255,.85) 70%, #fff)",
    trailGlow: "0 0 10px 2px rgba(69,227,255,.6)",
  },
} as const;
