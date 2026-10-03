// Night Transit "Ring flight" (design-system 4.2 Portal; the concept mockup's
// `Portal.set(p)`, 1100 ms). A glowing ring leaves the activated station,
// flies to the centre and grows on a p^2.27 curve while the city we leave
// zooms toward the camera under a blurred copy, the zoom ghosts and a dim and
// tint around the ring; 132 light streaks rush outward, the old panels fly
// past the camera, a train light runs along the route bar to the destination
// station, and the destination city is revealed through a circular lens
// (scaled, its content counter-scaled, drifting from 1.4x to 1x toward the
// destination's landmark). Every layer's function of p is sampled into
// transform and opacity keyframes (33 offsets) at Prepare, split at
// `revealAt`: phase A runs to p 0.8 and holds; phase B finishes the flight,
// flashes, fades the lens into the destination world and lands the panels.
//
// Where the layers live (so a review freeze poses every one and a hidden
// window finishes every one):
// - in the world's slots (the mockup's `#worlds`): the zoom (slot A), the
//   blurred copy (inside the city's drifting art), the ghosts and the dim and
//   tint (slot A, the dim and tint counter-transformed so they stay put), the
//   glass fading out, and the destination world (slot B);
// - in the portal root: the streaks, the lens, the ring (three levels of
//   detail, its turn folded into its keyframes), the flash and the caption;
// - in the keep container, on top: a still copy of the title strip (the
//   mockup draws its route bar above the portal, so the streaks and the ring
//   pass under its shade) lighting the destination station, and the train.
// Prepare builds everything from textures baked at idle and pre-paints the
// portal root's layers at opacity .001, so Commit only starts animations.
// Raw colours and durations are allowed in this module (plan 6.6).

import { experienceNightMessages as enNight } from "../../../../i18n/catalogs/en/experienceNight";
import { experienceNightMessages as trNight } from "../../../../i18n/catalogs/tr/experienceNight";
import { syncSwitcherScroll } from "../../../../app/shell/useSwitcherScroller";
import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { shortId } from "../../../format/shortId";
import type { PortalDirector, PortalRequest, PreparedPortal, RegionTarget } from "../../../theme/themePack";
import { userTextLang } from "../../../theme/userTextLang";
import { choreograph, type Choreography, type LayerAnimation } from "../../../ui/motion/choreograph";
import { curveKeyframes } from "../../../ui/motion/sampleCurve";
import { PORTAL_LAYER_ATTRIBUTE } from "../../../ui/portal/types";
import { framingOf, placeBox } from "../art/renderPlace";
import { lineCode } from "../decor/SpaceHeader";
import { lineColor } from "../palettes";
import {
  NIGHT_LOOPS,
  RING_FLIGHT,
  RING_QUICK,
  SAMPLES,
  captionOpacity,
  clamp01,
  easeInCubic,
  easeOutCubic,
  flashOpacity,
  ghostEnvelope,
  lensFocus,
  lensZoom,
  lerp,
  phaseWindows,
  ringOpacity,
  ringRadius,
  ringTravel,
  smooth,
  streakOpacity,
  streakScale,
  tintOpacity,
  trainOpacity,
  trainTravel,
  worldBlur,
  worldZoom,
  type PhaseTiming,
} from "./curves";
import {
  DRIFT_REST,
  OPACITY_FLOOR,
  PORTAL_PAINT,
  RING_LODS,
  STREAK_EXTENT,
  buildPlace,
  clearPlace,
  claimPlaceView,
  paintRadial,
  placeTextureKey,
  paintDpr,
  placeViewIn,
  placeViewGeneration,
  requestPlace,
  requestRing,
  requestStreaks,
  requestWorldBlur,
  requestWorldGhost,
  ringLodExtent,
  showTexture,
  smallCanvas,
  type PlaceRequest,
  type PlaceView,
} from "./layers";
import { syncAnatomy } from "../../../ui/anatomy";

export interface RingFlightOptions {
  /** The quick variant (4.2: 440 ms; no zoom, ghosts, streaks, flash or caption). */
  quick: boolean;
  /** The title strip's copy above the flight (omitted in the handoff, which has no route bar). */
  routeBar: boolean;
  /** The train light running along the route bar to the destination station. */
  train: boolean;
}

/** Where the destination's landmark sits in its full-frame world at 1440 x 900 (the mockup's `focusOf`). */
const LANDMARK_AT: Readonly<Record<"tokyo" | "istanbul", readonly [number, number]>> = {
  istanbul: [841, 459],
  tokyo: [1030, 330],
};

/** The lens stays empty until the ring is this wide (below it the counter-scale is huge and nothing shows). */
const LENS_MIN_R = 60;

/** The ring's levels of detail take over from each other across these progress windows. */
const RING_SWAPS = [
  [0.58, 0.66],
  [0.74, 0.82],
] as const;

/** The ring's sweeps turn once in this long (the mockup's `.ring__sweep`). */
const RING_TURN_MS = 2_800;

/** The ghosts scale by this much about the ring, inside the zooming slot. */
const GHOST_SCALE = 1.07;

/** Layers are pre-painted this faint at Prepare, so their raster happens before the click. */
const PREPAINT = String(OPACITY_FLOOR);

type Point = readonly [number, number];

/** A rectangle in zoomed CSS px (a DOMRect fits). */
type Box = Pick<DOMRect, "left" | "top" | "width" | "height">;

export interface Geometry {
  w: number;
  h: number;
  origin: Point;
  target: Point;
  focus: Point;
  rEnd: number;
  lensRadius: number;
}

/** The pack's words for the document's language (a portal runs outside React). */
function nightText(doc: Document): typeof enNight | typeof trNight {
  return doc.documentElement.lang.toLowerCase().startsWith("tr") ? trNight : enNight;
}

function focusOf(place: PlaceRef, w: number, h: number): Point {
  if (place.kind !== "artwork") return [w / 2, 0.467 * h];
  const [x, y] = LANDMARK_AT[place.id];
  return [(x / 1440) * w, (y / 900) * h];
}

/** A rectangle measured in the page, in zoomed CSS px (design-system 8.8). */
function zoomed(rect: DOMRect, zoom: number): DOMRect {
  return new DOMRect(rect.x / zoom, rect.y / zoom, rect.width / zoom, rect.height / zoom);
}

/** The activated item's porthole (a station pill's round end), else its centre, else the top middle. */
function originOf(rect: Box | null, w: number): Point {
  if (rect === null) return [w / 2, 26];
  const pill = rect.width > rect.height * 1.5 && rect.height <= 40;
  return pill
    ? [rect.left + rect.height / 2, rect.top + rect.height / 2]
    : [rect.left + rect.width / 2, rect.top + rect.height / 2];
}

/** The flight's geometry in a `w` x `h` window, from the activated item's rectangle (zoomed CSS px). */
export function geometryOf(w: number, h: number, origin: Box | null, place: PlaceRef): Geometry {
  const rEnd = Math.max(1286, (1.1 * Math.hypot(w, h)) / 2);
  return {
    w,
    h,
    origin: originOf(origin, w),
    target: [w / 2, 0.471 * h],
    focus: focusOf(place, w, h),
    rEnd,
    lensRadius: Math.max(1100, rEnd),
  };
}

interface Pose {
  cx: number;
  cy: number;
  r: number;
  /** The lens's scale and its content's counter-scaled matrix (a, e, f). */
  s: number;
  view: { a: number; e: number; f: number };
}

/** The mockup's lens: a clip scaled by s, its content by z / s, the focus drifting from the ring (k 1) to the landmark (k 0). */
function lensPose(g: Geometry, cx: number, cy: number, r: number, z: number, k: number): Pose {
  const s = Math.max(r / g.lensRadius, 0.0005);
  const [qx, qy] = g.focus;
  const Qx = qx + (cx - qx) * k;
  const Qy = qy + (cy - qy) * k;
  const a = z / s;
  const tx = cx + (Qx - cx) / s - a * qx;
  const ty = cy + (Qy - cy) / s - a * qy;
  return { cx, cy, r, s, view: { a, e: tx + g.lensRadius - cx, f: ty + g.lensRadius - cy } };
}

/** The full flight's pose at p. */
function flightPose(g: Geometry, p: number): Pose {
  const m = ringTravel(p);
  return lensPose(
    g,
    lerp(g.origin[0], g.target[0], m),
    lerp(g.origin[1], g.target[1], m),
    ringRadius(p, g.rEnd),
    lensZoom(p),
    lensFocus(p),
  );
}

/** The quick flight's pose at its own progress q: the lens grows (ease-in) to 0.8 R_end by revealAt, then to R_end in 80 ms. */
function quickPose(g: Geometry, q: number): Pose {
  const split = RING_QUICK.revealAt / RING_QUICK.duration;
  const a = clamp01(q / split);
  const m = easeOutCubic(a);
  const held = 14 + (0.8 * g.rEnd - 14) * easeInCubic(a);
  const b = clamp01((q - split) / (80 / RING_QUICK.duration));
  const r = q <= split ? held : lerp(0.8 * g.rEnd, g.rEnd, easeOutCubic(b));
  return lensPose(g, lerp(g.origin[0], g.target[0], m), lerp(g.origin[1], g.target[1], m), r, 1, 0);
}

function matrix(scale: number, x: number, y: number): string {
  return `matrix(${scale.toFixed(5)}, 0, 0, ${scale.toFixed(5)}, ${x.toFixed(2)}, ${y.toFixed(2)})`;
}

/** A uniform scale by `k` about the point (x, y), for a layer whose transform origin is its top left. */
function scaleAbout(k: number, x: number, y: number): string {
  return matrix(k, x * (1 - k), y * (1 - k));
}

function at(q: Pose): string {
  return `translate(${q.cx.toFixed(2)}px, ${q.cy.toFixed(2)}px)`;
}

/** `frame(p)` sampled over the progress window [p0, p1] into keyframes. */
function sampled(p0: number, p1: number, frame: (p: number) => Keyframe): Keyframe[] {
  const values: number[] = [];
  for (let index = 0; index < SAMPLES; index += 1) values.push(lerp(p0, p1, index / (SAMPLES - 1)));
  return curveKeyframes(values, frame);
}

/** Ring level `index`'s share at p: each takes over from the one before across its swap window. */
export function ringLodOpacity(index: number, p: number): number {
  const into = index === 0 ? 1 : smooth(RING_SWAPS[index - 1][0], RING_SWAPS[index - 1][1], p);
  const out = index === RING_LODS.length - 1 ? 0 : smooth(RING_SWAPS[index][0], RING_SWAPS[index][1], p);
  return into * (1 - out);
}

/** What a flight is made of, measured at Prepare. */
export interface FlightPlan {
  g: Geometry;
  quick: boolean;
  /** The ring's sweeps turn (not under reduced motion). */
  spin: boolean;
  /** The train light's run along the route bar (x from and to), when it runs. */
  train: { from: number; to: number } | null;
}

/** One layer's keyframes in one phase, by the layer's name. */
export interface FlightTrack {
  name: string;
  phase: "A" | "B";
  duration: number;
  keyframes: Keyframe[];
}

function maxOpacity(keyframes: readonly Keyframe[]): number {
  return keyframes.reduce((max, frame) => Math.max(max, typeof frame.opacity === "number" ? frame.opacity : 1), 0);
}

/**
 * Every layer's keyframes in both phases (pure; `prepare` binds them to
 * elements). A layer that stays transparent through a phase gets no track
 * there, so nothing invisible animates; the others never reach opacity 0.
 */
export function ringFlightTracks(plan: FlightPlan): FlightTrack[] {
  const { g, quick } = plan;
  const timing = quick ? RING_QUICK : RING_FLIGHT;
  const { a: aMs, b: bMs, progressA: pA } = phaseWindows(timing);
  const pose = (p: number) => (quick ? quickPose(g, p) : flightPose(g, p));
  const tracks: FlightTrack[] = [];
  const add = (name: string, phase: "A" | "B", duration: number, keyframes: Keyframe[]) => {
    if (maxOpacity(keyframes) <= 0) return;
    const floored = keyframes.map((frame) =>
      typeof frame.opacity === "number" ? { ...frame, opacity: Math.max(OPACITY_FLOOR, frame.opacity) } : frame,
    );
    tracks.push({ name, phase, duration, keyframes: floored });
  };
  const both = (name: string, frame: (p: number) => Keyframe) => {
    add(name, "A", aMs, sampled(0, pA, frame));
    add(name, "B", bMs, sampled(pA, 1, frame));
  };

  both("lens", (p) => {
    const q = pose(p);
    const fade = p <= pA ? 1 : 1 - smooth(pA + (1 - pA) * 0.35, 1, p);
    return { transform: `${at(q)} scale(${q.s.toFixed(5)})`, opacity: q.r < LENS_MIN_R ? 0 : fade };
  });
  both("view", (p) => {
    const q = pose(p);
    return { transform: matrix(q.view.a, q.view.e, q.view.f) };
  });
  const ringEnvelope = (p: number) =>
    quick ? (p <= pA ? smooth(0, 0.05, p) : 1 - smooth(pA, pA + 120 / RING_QUICK.duration, p)) : ringOpacity(p);
  const levels = quick ? 1 : RING_LODS.length;
  for (let index = 0; index < levels; index += 1) {
    const lod = RING_LODS[index];
    both(`ring-${index}`, (p) => {
      const q = pose(p);
      const turn = plan.spin ? ((p * timing.duration) / RING_TURN_MS) * 360 : 0;
      return {
        transform: `${at(q)} scale(${(q.r / lod.base).toFixed(5)}) rotate(${turn.toFixed(2)}deg)`,
        opacity: ringEnvelope(p) * (quick ? 1 : ringLodOpacity(index, p)),
      };
    });
  }
  // The dim and tint stay put while the slot zooms (counter-scaled about the same point).
  both("overlay", (p) => {
    const q = pose(p);
    const z = quick ? 1 : worldZoom(p);
    const rise = quick ? smooth(0, 1, p / pA) : tintOpacity(p);
    return { transform: scaleAbout(1 / z, q.cx, q.cy), opacity: p <= pA ? rise : 1 - smooth(pA, 1, p) };
  });
  if (!quick) {
    both("world", (p) => {
      const q = pose(p);
      return { transform: scaleAbout(worldZoom(p), q.cx, q.cy) };
    });
    add("blur", "A", aMs, sampled(0, pA, (p) => ({ opacity: worldBlur(p) })));
    both("ghost", (p) => {
      const q = pose(p);
      return { transform: scaleAbout(GHOST_SCALE, q.cx, q.cy), opacity: ghostEnvelope(p) * 0.32 };
    });
    both("streaks", (p) => {
      const q = pose(p);
      return { transform: `${at(q)} scale(${streakScale(p).toFixed(4)})`, opacity: streakOpacity(p) };
    });
    add(
      "caption",
      "A",
      aMs,
      sampled(0, pA, (p) => {
        const q = pose(p);
        const y = Math.min(q.cy + q.r + 30, g.h - 164);
        return { transform: `translate(-50%, ${y.toFixed(1)}px)`, opacity: captionOpacity(p) };
      }),
    );
    add("flash", "B", bMs, sampled(pA, 1, (p) => ({ opacity: flashOpacity(p) })));
  }
  // The glass cannot follow flying panels: it fades out as they start.
  add("glass", "A", 60, [{ opacity: 1 }, { opacity: 0 }]);
  add("slot-b", "B", bMs, [{ opacity: 0 }, { opacity: 1 }]);
  const train = plan.train;
  if (train !== null) {
    both("train", (p) => {
      const travel = quick ? easeOutCubic(clamp01(p / pA)) : trainTravel(p);
      const fade = quick ? (p <= pA ? smooth(0, 0.2, p) : 1 - smooth(pA, 1, p)) : trainOpacity(p);
      return { transform: `translateX(${lerp(train.from, train.to, travel).toFixed(1)}px)`, opacity: fade };
    });
    // The destination's halo lights up and turns as the route bar's does (`.stn.is-arriving`).
    add(
      "halo",
      "A",
      aMs,
      sampled(0, pA, (p) => {
        const turn = plan.spin ? ((p * timing.duration) / NIGHT_LOOPS.halo) * 360 : 0;
        return { transform: `rotate(${turn.toFixed(2)}deg)`, opacity: clamp01(p / (0.1 * pA)) };
      }),
    );
  }
  return tracks;
}

function el(doc: Document, part: string, style: Partial<CSSStyleDeclaration>, portalLayer = false): HTMLElement {
  const element = doc.createElement("div");
  element.dataset.scope = "night-portal";
  element.dataset.part = part;
  syncAnatomy(element);
  element.setAttribute("aria-hidden", "true");
  if (portalLayer) element.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
  Object.assign(element.style, style);
  return element;
}

/** A portal-root layer pre-painted faint (the engine shows the root's layers at Commit; this one rasters now). */
function prepainted(element: HTMLElement): HTMLElement {
  element.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
  element.style.opacity = PREPAINT;
  element.style.visibility = "visible";
  return element;
}

/** A canvas showing a cached texture, `half` CSS px on each side of its centre, which sits at (0, 0). */
function textureLayer(doc: Document, part: string, key: string | null, half: number): HTMLCanvasElement {
  const canvas = doc.createElement("canvas");
  canvas.dataset.scope = "night-portal";
  canvas.dataset.part = part;
  syncAnatomy(canvas);
  canvas.setAttribute("aria-hidden", "true");
  Object.assign(canvas.style, {
    position: "absolute",
    inset: "auto",
    display: "block",
    maxWidth: "none",
    left: `${-half}px`,
    top: `${-half}px`,
    width: `${half * 2}px`,
    height: `${half * 2}px`,
  });
  if (key !== null) void showTexture(canvas, key);
  return canvas;
}

/** The caption's name steps down for long names, then ends in an ellipsis inside the window (PN-C-17). */
function captionSize(label: string): number {
  const length = [...label].length;
  return length <= 12 ? 72 : length <= 18 ? 56 : 44;
}

/** The caption "NOW ARRIVING / [code] NAME / facts . id" (the mockup's `.portal__caption`), reported facts only. */
function buildCaption(doc: Document, req: PortalRequest, spaceId: string | null, line: string, g: Geometry): HTMLElement {
  const text = nightText(doc);
  const paint = PORTAL_PAINT.caption;
  const caption = el(doc, "caption", {
    position: "absolute",
    inset: "auto",
    left: `${g.w / 2}px`,
    top: "0",
    textAlign: "center",
    whiteSpace: "nowrap",
  });
  // Painted with the caption (one small layer), not as a layer of its own.
  const backdrop = el(doc, "caption-backdrop", {
    position: "absolute",
    left: "-140px",
    top: "-36px",
    width: "calc(100% + 280px)",
    height: "calc(100% + 66px)",
    background: `radial-gradient(closest-side, ${paint.backdrop.map(([stop, color]) => `${color} ${stop * 100}%`).join(", ")})`,
  });
  const kicker = el(doc, "caption-kicker", {
    position: "relative",
    font: "600 12.5px/1 var(--hub-font-display)",
    letterSpacing: ".34em",
    textTransform: "uppercase",
    color: paint.kicker,
    textShadow: paint.kickerGlow,
  });
  kicker.textContent = text.portal.kicker;
  const value = el(doc, "caption-name", {
    position: "relative",
    marginTop: "10px",
    display: "flex",
    alignItems: "center",
    justifyContent: "center",
    gap: "16px",
    maxWidth: `${g.w - 160}px`,
    font: `600 ${captionSize(req.to.label)}px/.9 var(--hub-font-display)`,
    letterSpacing: ".12em",
    textTransform: "uppercase",
    color: paint.name,
    textShadow: paint.nameGlow,
  });
  const lang = userTextLang(req.to.label);
  const code = spaceId === null ? req.to.code : lineCode(spaceId, req.to.label);
  if (code !== undefined) {
    const badge = el(doc, "caption-badge", {
      width: "40px",
      height: "40px",
      borderRadius: "50%",
      display: "grid",
      placeItems: "center",
      flex: "none",
      paddingTop: "1px",
      background: paint.badge,
      color: paint.badgeText,
      font: "600 16px/1 var(--hub-font-display)",
      letterSpacing: ".02em",
      textShadow: "none",
      boxShadow: `inset 0 0 0 4px ${line}, 0 0 22px color-mix(in srgb, ${line} 70%, transparent)`,
    });
    badge.textContent = code;
    if (lang !== undefined) badge.lang = lang;
    value.append(badge);
  }
  const name = doc.createElement("span");
  Object.assign(name.style, { minWidth: "0", overflow: "hidden", textOverflow: "ellipsis" });
  name.textContent = req.to.label;
  if (lang !== undefined) name.lang = lang;
  value.append(name);
  caption.append(backdrop, kicker, value);

  const facts: HTMLElement[] = [];
  const fact = (content: string, style: Partial<CSSStyleDeclaration> = {}) => {
    const span = doc.createElement("span");
    Object.assign(span.style, style);
    span.textContent = content;
    facts.push(span);
  };
  if (spaceId !== null) fact(shortId(spaceId), { font: "400 11.5px/1 var(--hub-font-mono)", color: paint.code });
  if (req.to.facts?.members !== undefined) fact(text.portal.members(req.to.facts.members));
  if (req.to.facts?.channels !== undefined) fact(text.portal.channels(req.to.facts.channels));
  if (facts.length > 0) {
    const meta = el(doc, "caption-meta", {
      position: "relative",
      marginTop: "12px",
      display: "flex",
      alignItems: "center",
      justifyContent: "center",
      gap: "10px",
      font: "400 13.5px/1 var(--hub-font-ui)",
      color: paint.meta,
    });
    facts.forEach((span, index) => {
      if (index > 0) {
        meta.append(el(doc, "caption-dot", { width: "3px", height: "3px", borderRadius: "50%", background: paint.dot }));
      }
      meta.append(span);
    });
    caption.append(meta);
  }
  return caption;
}

/** A region's parts share one transform origin at (50 %, `y`) of the region's rectangle. */
function originsFor(target: RegionTarget, y: number, zoom: number): [HTMLElement, string][] {
  const ox = target.rect.left + target.rect.width / 2;
  const oy = target.rect.top + target.rect.height * y;
  return target.parts.map((part) => {
    const box = zoomed(part.getBoundingClientRect(), zoom);
    return [part, `${(ox - box.left).toFixed(1)}px ${(oy - box.top).toFixed(1)}px`];
  });
}

function stationSelector(key: string): string {
  return `[data-scope="switcher"][data-part="item"][data-switcher-item="${CSS.escape(key)}"]`;
}

const MORE_SELECTOR = '[data-scope="switcher"][data-part="entry"][data-kind="more"] [data-part="item"]';

/**
 * Where the train heads: the destination's station, or the More station when
 * the destination waits behind it (PN-C-10).
 */
function arrivalTarget(bar: ParentNode, key: string): HTMLElement | null {
  const station = bar.querySelector<HTMLElement>(stationSelector(key));
  if (station !== null && station.closest("[data-overflow]") === null) return station;
  return bar.querySelector<HTMLElement>(MORE_SELECTOR);
}

/**
 * A still copy of the title strip, the portal root's top layer: the
 * canvases' pictures copied, ids, landmarks, names, focus stops and item
 * keys dropped, inert, inside a shell-root frame so the skin's rules apply. The destination (or More) is
 * marked arriving, as the mockup lights it while the train heads there; the
 * station we leave keeps its wash until Settle (PN-V-22).
 */
function stripCopy(
  doc: Document,
  strip: HTMLElement,
  arrivalKey: string,
  zoom: number,
): { frame: HTMLElement; halo: HTMLElement | null } {
  const frame = doc.createElement("div");
  const shellRoot = strip.closest<HTMLElement>('[data-scope="shell"][data-part="root"]');
  for (const { name, value } of shellRoot === null ? [] : [...shellRoot.attributes]) {
    if (name.startsWith("data-")) frame.setAttribute(name, value);
  }
  frame.dataset.scope = "shell";
  frame.dataset.part = "root";
  syncAnatomy(frame);
  frame.setAttribute("aria-hidden", "true");
  frame.inert = true;
  const copy = strip.cloneNode(true) as HTMLElement;
  const box = zoomed(strip.getBoundingClientRect(), zoom);
  Object.assign(copy.style, {
    position: "absolute",
    left: `${box.left}px`,
    top: `${box.top}px`,
    width: `${box.width}px`,
    height: `${box.height}px`,
  });
  for (const element of [copy, ...copy.querySelectorAll<HTMLElement>("[id], [data-region], [data-tauri-drag-region]")]) {
    element.removeAttribute("id");
    element.removeAttribute("data-region");
    element.removeAttribute("data-tauri-drag-region");
  }
  const sources = [...strip.querySelectorAll("canvas")];
  const copies = [...copy.querySelectorAll("canvas")];
  sources.forEach((source, index) => {
    const target = copies[index];
    if (target === undefined || source.width === 0 || source.height === 0) return;
    target.width = source.width;
    target.height = source.height;
    target.getContext("2d")?.drawImage(source, 0, 0);
  });
  frame.append(copy);
  const target = arrivalTarget(copy, arrivalKey);
  const arriving = target !== null && target.dataset.current === undefined ? target : null;
  arriving?.setAttribute("data-arriving", "");
  const halo = arriving?.querySelector<HTMLElement>('[data-scope="night-route"][data-part="halo"]') ?? null;
  // Nothing in the copy answers for the live bar: no names, focus stops or item keys.
  const naming = ["aria-label", "aria-current", "aria-expanded", "aria-haspopup", "aria-controls", "tabindex"];
  const keys = ["data-switcher-item", "data-switcher-more", "data-focus-target", "data-focus-origin"];
  for (const element of [copy, ...copy.querySelectorAll<HTMLElement>("*")]) {
    for (const name of [...naming, ...keys]) element.removeAttribute(name);
  }
  return { frame, halo };
}

export function createRingFlight(options: RingFlightOptions): PortalDirector {
  const timing: PhaseTiming = options.quick ? RING_QUICK : RING_FLIGHT;
  return {
    duration: timing.duration,
    coverAt: timing.coverAt,
    revealAt: timing.revealAt,
    async prepare(req, ctx): Promise<PreparedPortal> {
      const doc = ctx.root.ownerDocument;
      const view = doc.defaultView;
      const zoom = view === null || ctx.viewport.w === 0 ? 1 : view.innerWidth / ctx.viewport.w;
      const { w, h, dpr } = ctx.viewport;
      const spaceId = req.arrivalKey.startsWith("space:") ? req.arrivalKey.slice("space:".length) : null;
      const line = lineColor(spaceId ?? req.arrivalKey, req.to.place);

      // -- the route bar: where the flight starts and the train heads ------------------------
      const strip = options.routeBar ? ctx.regions.chrome : null;
      const target = strip === null ? null : arrivalTarget(strip, req.arrivalKey);
      const targetThumb = target?.querySelector<HTMLElement>('[data-part="thumb"]') ?? target;
      const thumbBox = targetThumb === null ? null : zoomed(targetThumb.getBoundingClientRect(), zoom);
      const g = geometryOf(w, h, req.from.origin ?? thumbBox, req.to.place);
      let train: { from: number; to: number } | null = null;
      if (strip !== null && options.train && thumbBox !== null) {
        const current = strip.querySelector<HTMLElement>(
          '[data-scope="switcher"][data-part="item"][data-current] [data-part="thumb"]',
        );
        const from = current === null ? null : zoomed(current.getBoundingClientRect(), zoom);
        train = { from: from === null ? g.origin[0] : from.left + from.width / 2, to: thumbBox.left + thumbBox.width / 2 };
      }

      // -- the textures (baked at idle; the full flight waits for them, the quick one does not) --
      const slotA = ctx.world.slotA();
      const slotB = ctx.world.slotB();
      const shown = placeViewIn(slotA);
      const worldRequest: PlaceRequest = {
        place: req.to.place,
        kind: "world",
        w,
        h,
        dpr,
        framing: framingOf(req.to.place, "world"),
        lite: false,
      };
      /** The ring's resting centre in the leaving world's art (for the ghosts' relative scale). */
      const ghostCenter = (request: PlaceRequest): Point => {
        const art = placeBox(request.w, request.h, request.framing);
        const ox = art.width / 2;
        const oy = art.height * 0.4;
        return [(g.target[0] - art.left - ox) / 1.02 + ox, (g.target[1] - art.top - oy) / 1.02 + oy];
      };
      const [blurKey, ghostKey, streakKey, ...ringKeys] = options.quick
        ? await Promise.all([null, null, null, requestRing(RING_LODS[0], true)])
        : await Promise.all([
            shown === null ? null : requestWorldBlur(shown.key, paintDpr(shown.request), true, shown.request),
            shown === null ? null : requestWorldGhost(shown.request, ghostCenter(shown.request), true),
            requestStreaks(true),
            ...RING_LODS.map((lod) => requestRing(lod, true)),
            requestPlace(worldRequest, true).then(() => null),
          ]);

      // -- the world behind the shell --------------------------------------------------------
      const held = placeViewIn(slotB);
      const worldB: PlaceView =
        held !== null && held.key === placeTextureKey(worldRequest)
          ? held
          : buildPlace(slotB, worldRequest, { soon: true });
      const worldGeneration = claimPlaceView(worldB);
      const extras: HTMLElement[] = [];
      let blurred: HTMLCanvasElement | null = null;
      let ghost: HTMLElement | null = null;
      if (shown !== null && blurKey !== null) {
        blurred = doc.createElement("canvas");
        blurred.dataset.scope = "night-portal";
        blurred.dataset.part = "blur";
        syncAnatomy(blurred);
        Object.assign(blurred.style, {
          position: "absolute",
          display: "block",
          maxWidth: "none",
          inset: "0",
          width: "100%",
          height: "100%",
          opacity: PREPAINT,
        });
        void showTexture(blurred, blurKey);
        shown.art.append(blurred);
        extras.push(blurred);
      }
      if (shown !== null && ghostKey !== null) {
        ghost = el(doc, "ghost", {
          position: "absolute",
          inset: "0",
          opacity: "0",
          transformOrigin: "0 0",
          mixBlendMode: "screen",
          pointerEvents: "none",
        });
        const canvas = doc.createElement("canvas");
        const art = shown.art.style;
        Object.assign(canvas.style, {
          position: "absolute",
          display: "block",
          maxWidth: "none",
          left: art.left,
          top: art.top,
          width: art.width,
          height: art.height,
          transformOrigin: "50% 40%",
          transform: DRIFT_REST,
        });
        void showTexture(canvas, ghostKey);
        ghost.append(canvas);
        slotA.append(ghost);
        extras.push(ghost);
      }
      // The dim (the mockup's brightness .7) and, in the full flight, the tint around the ring: one small canvas.
      const overlay = smallCanvas(doc, w, h, (overlayCtx, ow, oh) => {
        overlayCtx.fillStyle = PORTAL_PAINT.dim;
        overlayCtx.fillRect(0, 0, ow, oh);
        if (!options.quick) paintRadial(overlayCtx, ow, oh, g.target[0], g.target[1], PORTAL_PAINT.tint);
      });
      overlay.dataset.scope = "night-portal";
      overlay.dataset.part = "overlay";
      syncAnatomy(overlay);
      overlay.setAttribute("aria-hidden", "true");
      Object.assign(overlay.style, { opacity: PREPAINT, transformOrigin: "0 0", pointerEvents: "none" });
      slotA.append(overlay);
      extras.push(overlay);

      // -- above the shell: streaks, lens, ring, flash, caption --------------------------------
      const streaks = streakKey === null ? null : prepainted(textureLayer(doc, "streaks", streakKey, STREAK_EXTENT));
      if (streaks !== null) ctx.root.append(streaks);
      const lens = prepainted(
        el(doc, "lens", {
          position: "absolute",
          inset: "auto",
          left: `${-g.lensRadius}px`,
          top: `${-g.lensRadius}px`,
          width: `${g.lensRadius * 2}px`,
          height: `${g.lensRadius * 2}px`,
          borderRadius: "50%",
          overflow: "hidden",
        }),
      );
      const lensView = el(doc, "view", {
        position: "absolute",
        left: "0",
        top: "0",
        width: `${w}px`,
        height: `${h}px`,
        transformOrigin: "0 0",
      });
      const lensWorld = el(doc, "lens-world", { position: "absolute", inset: "0" });
      buildPlace(lensWorld, worldRequest, { soon: true, glass: false, life: false });
      const farthest = Math.hypot(w / 2, h / 2);
      const vignette = smallCanvas(doc, w, h, (vctx, vw, vh) =>
        paintRadial(
          vctx,
          vw,
          vh,
          vw / 2,
          vh / 2,
          PORTAL_PAINT.lensVignette.map(([stop, color]) => [stop * farthest, color] as const),
        ),
      );
      // The lens only clips (a round clip the compositor applies, nothing to raster); its ink is a
      // small canvas under the destination, shown until the picture paints.
      const ink = smallCanvas(doc, w, h, (inkCtx, iw, ih) => {
        inkCtx.fillStyle = PORTAL_PAINT.lensBackground;
        inkCtx.fillRect(0, 0, iw, ih);
      });
      lensView.append(ink, lensWorld, vignette);
      lens.append(lensView);
      ctx.root.append(lens);
      const rings = (options.quick ? RING_LODS.slice(0, 1) : RING_LODS).map((lod, index) =>
        prepainted(textureLayer(doc, `ring-${index}`, ringKeys[index] ?? null, ringLodExtent(lod))),
      );
      ctx.root.append(...rings);
      let flash: HTMLElement | null = null;
      let caption: HTMLElement | null = null;
      if (!options.quick) {
        const reach = Math.hypot(w / 2, 0.52 * h);
        flash = prepainted(
          smallCanvas(doc, w, h, (fctx, fw, fh) =>
            paintRadial(fctx, fw, fh, fw / 2, fh * 0.48, PORTAL_PAINT.flash.map(([stop, color]) => [stop * reach, color] as const)),
          ),
        );
        flash.dataset.scope = "night-portal";
        flash.dataset.part = "flash";
        syncAnatomy(flash);
        caption = prepainted(buildCaption(doc, req, spaceId, line, g));
        ctx.root.append(flash, caption);
      }

      // -- on top of the portal root: the title strip's copy (pre-painted like the rest, shown at
      //    Commit) and the train -------------------------------------------------------------------
      let halo: HTMLElement | null = null;
      let trainLight: HTMLElement | null = null;
      let stripFrame: HTMLElement | null = null;
      if (strip !== null) {
        const copy = stripCopy(doc, strip, req.arrivalKey, zoom);
        halo = copy.halo;
        stripFrame = prepainted(copy.frame);
        ctx.root.append(stripFrame);
        syncSwitcherScroll(strip, stripFrame);
        if (train !== null) {
          const box = zoomed(strip.getBoundingClientRect(), zoom);
          trainLight = el(doc, "train", {
            position: "absolute",
            left: "-13px",
            top: `${(box.top + box.height / 2 - 2).toFixed(1)}px`,
            width: "26px",
            height: "4px",
            borderRadius: "2px",
            background: PORTAL_PAINT.train.background,
            boxShadow: PORTAL_PAINT.train.glow,
            opacity: "0",
          });
          ctx.root.append(prepainted(trainLight));
        }
      }

      // -- region origins (measured now, set at Commit) --------------------------------------------
      const regions = [ctx.regions.nav, ctx.regions.stage, ctx.regions.context];
      const originsOut = regions.flatMap((region) => originsFor(region, 0.45, zoom));
      const originsIn = regions.flatMap((region) => originsFor(region, 0.46, zoom));
      const saved = new Map<HTMLElement, string>([[slotA, slotA.style.transformOrigin]]);
      const setOrigins = (origins: readonly [HTMLElement, string][]) => {
        for (const [part, origin] of origins) {
          if (!saved.has(part)) saved.set(part, part.style.transformOrigin);
          part.style.transformOrigin = origin;
        }
      };

      // -- every keyframe, computed now ---------------------------------------------------------------
      const tracks = ringFlightTracks({ g, quick: options.quick, spin: !ctx.reducedMotion, train });
      const glass = [...slotA.querySelectorAll<HTMLElement>('[data-scope="night-glass"][data-part="wrapper"]')];
      // The life of the city we leave and of the places on the flying panels (the station sign, the
      // voice stage): composited, they would re-raster at every zoom step of their layer.
      const lifeSelector = '[data-scope="night-place"]:is([data-part="beacon"], [data-part="trail"])';
      const life = options.quick
        ? []
        : [slotA, ...regions.flatMap((region) => region.parts)].flatMap((host) => [
            ...host.querySelectorAll<HTMLElement>(lifeSelector),
          ]);
      const layersOf: Readonly<Record<string, readonly Element[]>> = {
        lens: [lens],
        view: [lensView],
        ...Object.fromEntries(rings.map((ring, index) => [`ring-${index}`, [ring]])),
        overlay: [overlay],
        world: [slotA],
        blur: blurred === null ? [] : [blurred],
        ghost: ghost === null ? [] : [ghost],
        streaks: streaks === null ? [] : [streaks],
        caption: caption === null ? [] : [caption],
        flash: flash === null ? [] : [flash],
        glass,
        "slot-b": [slotB],
        train: trainLight === null ? [] : [trainLight],
        halo: halo === null ? [] : [halo],
      };
      // The portal root's layers are pre-painted where they first show (small), not at full size.
      const firstShown = (name: string): Keyframe | undefined => {
        const track = tracks.find((candidate) => candidate.name === name && candidate.phase === "A");
        const cue = tracks.find((candidate) => candidate.name === (name === "view" ? "lens" : name) && candidate.phase === "A");
        const index =
          cue?.keyframes.findIndex((frame) => typeof frame.opacity !== "number" || frame.opacity > OPACITY_FLOOR) ?? -1;
        return index < 0 ? undefined : track?.keyframes[index];
      };
      for (const name of ["lens", "view", "streaks", "caption", ...rings.map((_, index) => `ring-${index}`)]) {
        const pose = firstShown(name)?.transform;
        for (const element of layersOf[name] ?? []) {
          if (typeof pose === "string" && element instanceof HTMLElement) element.style.transform = pose;
        }
      }
      const phaseLayers = (phase: "A" | "B"): LayerAnimation[] =>
        tracks
          .filter((track) => track.phase === phase)
          .flatMap((track) =>
            (layersOf[track.name] ?? []).map((element) => ({
              element,
              keyframes: track.keyframes,
              timing: { duration: track.duration, easing: "linear" },
            })),
          );
      /** The old panels fly past the camera (the mockup's `--pp`), gone by coverAt. */
      const flights: [RegionTarget, (pp: number) => string][] = [
        [ctx.regions.nav, (pp) => `translateX(${(-150 * pp).toFixed(2)}px) scale(${(1 + 0.1 * pp).toFixed(4)})`],
        [ctx.regions.stage, (pp) => `scale(${(1 + 0.22 * pp).toFixed(4)})`],
        [ctx.regions.context, (pp) => `translateX(${(150 * pp).toFixed(2)}px) scale(${(1 + 0.1 * pp).toFixed(4)})`],
      ];
      const regionsOut: LayerAnimation[] = flights.flatMap(([region, frame]) => {
        const keyframes = sampled(0, 1, (q) => ({
          transform: frame(options.quick ? 0 : smooth(0, 1, q) / 1.08),
          // Never quite 0: the new route mounts under the held panels and its loops must stay composited.
          opacity: Math.max(OPACITY_FLOOR, 1 - smooth(0, 1, q)),
        }));
        return region.parts.map((element) => ({
          element,
          keyframes,
          timing: { duration: timing.coverAt, easing: "linear" },
        }));
      });
      /** The new panels land: fade in and settle from 0.965 (the mockup's `.shell.is-arriving`). */
      const regionsIn: LayerAnimation[] = regions
        .flatMap((region) => region.parts)
        .map((element) => ({
          element,
          keyframes: [
            { opacity: OPACITY_FLOOR, transform: "scale(.965)" },
            { opacity: 1, transform: "scale(1)" },
          ],
          timing: { duration: timing.duration - timing.revealAt, easing: "cubic-bezier(.16, 1, .3, 1)" },
        }));
      const phaseA = [...regionsOut, ...phaseLayers("A")];
      const phaseB = [...regionsIn, ...phaseLayers("B")];

      const scenes: Choreography[] = [];
      let disposed = false;
      return {
        async cover() {
          if (stripFrame !== null) stripFrame.style.opacity = "1";
          for (const element of life) element.style.visibility = "hidden";
          setOrigins(originsOut);
          slotA.style.transformOrigin = "0 0";
          const scene = choreograph(phaseA, { hold: true });
          scenes.push(scene);
          // Once faded, the leaving world's glass leaves the compositor for the rest of the flight.
          const fades = scene.animations.filter((animation) => {
            const target = animation.effect instanceof KeyframeEffect ? animation.effect.target : null;
            return target instanceof HTMLElement && glass.includes(target);
          });
          void Promise.all(fades.map((animation) => animation.finished)).then(
            () => {
              if (!disposed) for (const wrapper of glass) wrapper.style.display = "none";
            },
            () => undefined,
          );
          // The old panels' animations come first and end at coverAt; without panels, the scene's end.
          await (regionsOut.length > 0
            ? Promise.all(scene.animations.slice(0, regionsOut.length).map((animation) => animation.finished))
            : scene.finished);
        },
        async reveal() {
          setOrigins(originsIn);
          const scene = choreograph(phaseB, { hold: true });
          scenes.push(scene);
          await scene.finished;
        },
        dispose() {
          if (disposed) return;
          disposed = true;
          for (const scene of scenes) scene.cancel();
          for (const [part, origin] of saved) part.style.transformOrigin = origin;
          for (const wrapper of glass) wrapper.style.display = "";
          for (const element of life) element.style.visibility = "";
          for (const extra of extras) extra.remove();
          // A destination this preparation owns goes too unless a later owner claimed it or it is front.
          if (slotB.getAttribute("data-world-slot") === "back" && placeViewIn(slotB) === worldB &&
            placeViewGeneration(worldB) === worldGeneration) {
            clearPlace(slotB, worldB);
          }
        },
      };
    },
  };
}

export const spacePortal = createRingFlight({ quick: false, routeBar: true, train: true });
