// Aperture's baked portal pictures (design-system 4.3 "Portal", 5.3.4; the
// mockup's `.lb-*` barrel and its SVG iris), kept in the texture cache per
// look and pixel ratio, so a portal shows few layers:
//
//   - the barrel (`lens-barrel`): its drop shadow, the metal bevel and
//     silver ridge (conic metal), the rubber grip with its ribs and light,
//     the engraved ring's base, the inner step, the focus scale's ticks and
//     the red index dot. The ribs' turn while focusing cannot be seen (they
//     are even), so they are baked in; a portal draws the destination's
//     engraving onto its own copy (`engravedBarrel`), one layer in all;
//   - one blade and its shaded twin (`lens-blade`, `lens-blade-alt`): the
//     40 degree wedge beyond one side of the opening, with its seam, its
//     opening edge and the soft shade along it; nine canvases show them;
//   - the glass with its coating's glints (`lens-glass`) over the iris;
//   - the destination at the portal's framing (`lens-portal`) and its 15 px
//     blurred copy (`lens-portal-blur`, at a quarter of the size).
//
// The barrel's parts are drawn in its own 1000-unit space (the mockup's
// `viewBox="-500 -500 1000 1000"`, the iris of radius 396 inside). Each is
// baked once, at idle or at a portal's Prepare; nothing here runs in an
// animation frame. Raw colours are allowed in this module (plan 6.6).

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import type { LookId } from "../../../theme/experiences";
import type { TextureCache } from "../../../theme/themePack";
import { rasterizeSvg } from "../../../ui/art/artRaster";
import { catalogBitmap } from "../../../ui/art/catalogImages";
import { placeKey } from "../../../ui/art/placeModel";
import { requestQuietIdle } from "../../../ui/portal/appQuiet";
import { textureKey } from "../../../ui/portal/textureCache";
import { createBakeSurfaceScope, releaseBakeSurface } from "../../../ui/portal/bakeSurfaceScope";
import { sceneSvg } from "../art/renderPlace";
import { SCENE_H, SCENE_W } from "../art/scenes";
import { LENS_ART_VERSION } from "../artVersion";
import { REF, RIN } from "./curves";
import { syncAnatomy } from "../../../ui/anatomy";

/** The barrel's space: 1000 units, the lens's centre at 500. */
export const LENS_UNITS = 1_000;
/** The barrel texture's margin around the lens for its drop shadow (the mockup's 70 + 150 px). */
export const BARREL_MARGIN = 220;
/** The blade wedge's reach from its apex (it must cross the whole glass from any apex). */
export const BLADE_REACH = 860;
/** The blade canvas's extent around the apex: the wedge (70 to 110 degrees) and its shade. */
export const BLADE_BOX = { left: -330, top: -24, w: 660, h: BLADE_REACH + 48 } as const;

export type LensTextureKind = "lens-barrel" | "lens-blade" | "lens-blade-alt" | "lens-glass";

/** Each texture's CSS size in the barrel's units. */
export const TEXTURE_UNITS: Readonly<Record<LensTextureKind, { w: number; h: number }>> = {
  "lens-barrel": { w: LENS_UNITS + 2 * BARREL_MARGIN, h: LENS_UNITS + 2 * BARREL_MARGIN },
  "lens-blade": { w: BLADE_BOX.w, h: BLADE_BOX.h },
  "lens-blade-alt": { w: BLADE_BOX.w, h: BLADE_BOX.h },
  "lens-glass": { w: 2 * RIN, h: 2 * RIN },
};

/**
 * The scale a barrel part bakes at: the pixel ratio times 0.75 (the lens is
 * about 0.75 of its units wide where it is sharpest, at the pass), never
 * above 1.125: past the pass the lens grows out of the window, blurred by
 * speed.
 */
export function bakeScale(dpr: number): number {
  return Math.min(1.125, dpr * 0.75);
}

export function lensTextureKey(kind: LensTextureKind, look: LookId, dpr: number): string {
  const size = TEXTURE_UNITS[kind];
  const scale = bakeScale(dpr);
  return textureKey({
    look,
    kind,
    placeKey: `lens@${LENS_ART_VERSION}`,
    width: Math.round(size.w * scale),
    height: Math.round(size.h * scale),
    dpr: scale,
  });
}

function surface(width: number, height: number): { canvas: OffscreenCanvas; ctx: OffscreenCanvasRenderingContext2D } {
  const canvas = new OffscreenCanvas(Math.max(1, Math.round(width)), Math.max(1, Math.round(height)));
  try {
    const ctx = canvas.getContext("2d");
    if (ctx === null) throw new Error("no 2D context");
    return { canvas, ctx };
  } catch (error) {
    releaseBakeSurface(canvas);
    throw error;
  }
}

type Stops = readonly (readonly [number, string])[];

/** A CSS conic gradient (`from` degrees, 0 = up) as a canvas gradient about `(cx, cy)`. */
function conic(ctx: OffscreenCanvasRenderingContext2D, from: number, cx: number, cy: number, stops: Stops): CanvasGradient {
  const gradient = ctx.createConicGradient(((from - 90) * Math.PI) / 180, cx, cy);
  for (const [at, colour] of stops) gradient.addColorStop(at, colour);
  return gradient;
}

/** `--metal-sheen`. */
const METAL: Stops = [
  [0, "#F7F7F4"],
  [42 / 360, "#C8C9C3"],
  [96 / 360, "#FBFBF9"],
  [152 / 360, "#B3B4AE"],
  [204 / 360, "#EEEEEB"],
  [258 / 360, "#C1C2BC"],
  [312 / 360, "#FAFAF7"],
  [1, "#F7F7F4"],
];
/** `.lb-ridge`. */
const RIDGE: Stops = [
  [0, "#F4F4F1"],
  [0.18, "#BDBEB8"],
  [0.34, "#FAFAF8"],
  [0.52, "#ABACA6"],
  [0.68, "#EDEDEA"],
  [0.84, "#C4C5BF"],
  [1, "#F4F4F1"],
];

/** An annulus from `inner` to `outer` about `(cx, cy)`. */
function ring(ctx: OffscreenCanvasRenderingContext2D, cx: number, cy: number, inner: number, outer: number): void {
  ctx.beginPath();
  ctx.arc(cx, cy, outer, 0, Math.PI * 2);
  ctx.arc(cx, cy, inner, 0, Math.PI * 2, true);
  ctx.fill("evenodd");
}

function strokeCircle(ctx: OffscreenCanvasRenderingContext2D, cx: number, cy: number, r: number, width: number, colour: string): void {
  ctx.beginPath();
  ctx.arc(cx, cy, r, 0, Math.PI * 2);
  ctx.lineWidth = width;
  ctx.strokeStyle = colour;
  ctx.stroke();
}

/** The barrel (the mockup's `.lb-shadow`, `.lb-bevel`, `.lb-ridge` and the SVG's grip, rings, ticks and index). */
function paintBarrel(scale: number, make: typeof surface): ImageBitmap {
  const size = TEXTURE_UNITS["lens-barrel"].w;
  const { canvas, ctx } = make(size * scale, size * scale);
  ctx.scale(scale, scale);
  const c = size / 2;
  // `.lb-shadow`: 0 70px 150px -36px rgba(12,16,34,.55), 0 26px 60px -22px rgba(12,16,34,.42), outside the lens only.
  for (const [dy, blur, spread, alpha] of [
    [70, 150, -36, 0.55],
    [26, 60, -22, 0.42],
  ] as const) {
    ctx.save();
    ctx.shadowColor = `rgba(12,16,34,${alpha})`;
    ctx.shadowBlur = blur * scale;
    ctx.shadowOffsetY = dy * scale;
    ctx.fillStyle = "#000";
    ctx.beginPath();
    ctx.arc(c, c, 500 + spread, 0, Math.PI * 2);
    ctx.fill();
    ctx.restore();
  }
  ctx.save();
  ctx.globalCompositeOperation = "destination-out";
  ctx.beginPath();
  ctx.arc(c, c, 500, 0, Math.PI * 2);
  ctx.fill();
  ctx.restore();
  // `.lb-bevel`: the metal from 97.2 % of the radius out.
  ctx.fillStyle = conic(ctx, 190, c, c, METAL);
  ring(ctx, c, c, 486, 500);
  // The grip's base (r 469, 34 wide) and the engraved ring's base (r 422, 36 wide).
  strokeCircle(ctx, c, c, 469, 34, "#1C1D20");
  // The grip's ribs (`#lbGrip`: 30 wide, dashes 3.4 on 4.3) under its light (`#lbGripLight`).
  ctx.setLineDash([3.4, 4.3]);
  strokeCircle(ctx, c, c, 469, 30, "#34353A");
  ctx.setLineDash([]);
  const light = ctx.createLinearGradient(c - 486, c - 486, c + 486, c + 486);
  light.addColorStop(0, "rgba(255,255,255,.20)");
  light.addColorStop(0.42, "rgba(255,255,255,0)");
  light.addColorStop(0.7, "rgba(255,255,255,0)");
  light.addColorStop(1, "rgba(255,255,255,.08)");
  ctx.lineWidth = 34;
  ctx.strokeStyle = light;
  ctx.beginPath();
  ctx.arc(c, c, 469, 0, Math.PI * 2);
  ctx.stroke();
  strokeCircle(ctx, c, c, 422, 36, "#131417");
  // `.lb-ridge`: inset 48, from 97.3 % of its radius out.
  ctx.fillStyle = conic(ctx, 20, c, c, RIDGE);
  ring(ctx, c, c, 440, 452);
  strokeCircle(ctx, c, c, 440, 1, "rgba(255,255,255,.10)");
  // The inner step and its bright edge.
  strokeCircle(ctx, c, c, 400, 8, "#0B0C0E");
  strokeCircle(ctx, c, c, 403.6, 1, "rgba(255,255,255,.16)");
  // The focus scale: 72 ticks, every sixth long, the first left out for the index.
  ctx.strokeStyle = "#4A4B50";
  ctx.lineWidth = 1.6;
  ctx.lineCap = "round";
  ctx.beginPath();
  for (let index = 1; index < 72; index += 1) {
    const angle = (index * 5 * Math.PI) / 180;
    const r0 = 441.5;
    const r1 = index % 6 === 0 ? 451 : 446.5;
    ctx.moveTo(c + r0 * Math.sin(angle), c - r0 * Math.cos(angle));
    ctx.lineTo(c + r1 * Math.sin(angle), c - r1 * Math.cos(angle));
  }
  ctx.stroke();
  ctx.fillStyle = "#E2231A";
  ctx.beginPath();
  ctx.arc(c, c - 446, 4.6, 0, Math.PI * 2);
  ctx.fill();
  return canvas.transferToImageBitmap();
}

/**
 * One blade: the wedge between the rays at 70 and 110 degrees from its
 * apex, filled with the blades' gunmetal (lighter towards the opening), its
 * seam along the 70 degree ray (the extension of the previous side), the
 * opening's bright edge and soft shade along the 110 degree ray; the twin
 * carries the alternate blades' faint sheen (`#lbBladesAlt`).
 */
function paintBlade(scale: number, alt: boolean, make: typeof surface): ImageBitmap {
  const { canvas, ctx } = make(BLADE_BOX.w * scale, BLADE_BOX.h * scale);
  ctx.scale(scale, scale);
  ctx.translate(-BLADE_BOX.left, -BLADE_BOX.top);
  const ray = (degrees: number, length: number): [number, number] => [
    length * Math.cos((degrees * Math.PI) / 180),
    length * Math.sin((degrees * Math.PI) / 180),
  ];
  const [p1x, p1y] = ray(70, BLADE_REACH);
  const [p2x, p2y] = ray(110, BLADE_REACH);
  const wedge = () => {
    ctx.beginPath();
    ctx.moveTo(0, 0);
    ctx.lineTo(p1x, p1y);
    ctx.arc(0, 0, BLADE_REACH, (70 * Math.PI) / 180, (110 * Math.PI) / 180);
    ctx.closePath();
  };
  // `#lbBlade`: #4A4B52 near the light, #25262B, #0D0E10 far from it.
  const fill = ctx.createLinearGradient(0, 0, 0, BLADE_REACH);
  fill.addColorStop(0, "#3B3C42");
  fill.addColorStop(0.45, "#25262B");
  fill.addColorStop(1, "#0D0E10");
  wedge();
  ctx.fillStyle = fill;
  ctx.fill();
  if (alt) {
    ctx.fillStyle = "rgba(255,255,255,.045)";
    ctx.fill();
  }
  // The shade along the opening (`#lbShade`: 18 wide, blurred 7), falling on both sides of the edge.
  ctx.save();
  ctx.filter = `blur(${(7 * scale).toFixed(2)}px)`;
  ctx.strokeStyle = "rgba(0,0,0,.6)";
  ctx.lineWidth = 18;
  ctx.beginPath();
  ctx.moveTo(0, 0);
  ctx.lineTo(p2x * 0.5, p2y * 0.5);
  ctx.stroke();
  ctx.restore();
  // The seam (`#lbSeamsDark`, `#lbSeams`) along the 70 degree ray.
  ctx.lineCap = "butt";
  for (const [width, colour] of [
    [5, "rgba(0,0,0,.55)"],
    [1.5, "rgba(255,255,255,.22)"],
  ] as const) {
    ctx.strokeStyle = colour;
    ctx.lineWidth = width;
    ctx.beginPath();
    ctx.moveTo(0, 0);
    ctx.lineTo(p1x, p1y);
    ctx.stroke();
  }
  // The opening's edge (`#lbEdge`).
  ctx.strokeStyle = "rgba(255,255,255,.34)";
  ctx.lineWidth = 1.8;
  ctx.beginPath();
  ctx.moveTo(0, 0);
  ctx.lineTo(p2x, p2y);
  ctx.stroke();
  return canvas.transferToImageBitmap();
}

/** `.lb-coat`: the coating's glints, alone. */
function paintCoat(scale: number, make: typeof surface): ImageBitmap {
  const size = 2 * RIN;
  const { canvas, ctx } = make(size * scale, size * scale);
  ctx.scale(scale, scale);
  const c = RIN;
  ctx.fillStyle = conic(ctx, 214, c, c, [
    [0, "rgba(150,118,255,0)"],
    [16 / 360, "rgba(150,118,255,.34)"],
    [30 / 360, "rgba(80,210,190,.24)"],
    [46 / 360, "rgba(80,210,190,0)"],
    [176 / 360, "rgba(255,176,110,0)"],
    [196 / 360, "rgba(255,176,110,.20)"],
    [218 / 360, "rgba(255,176,110,0)"],
    [1, "rgba(255,176,110,0)"],
  ]);
  ctx.fillRect(0, 0, size, size);
  // The mask: clear inside 84 %, full from 90 % to 96 %, clear again by 99 %.
  const mask = ctx.createRadialGradient(c, c, 0, c, c, RIN);
  mask.addColorStop(0, "rgba(0,0,0,0)");
  mask.addColorStop(0.84, "rgba(0,0,0,0)");
  mask.addColorStop(0.9, "rgba(0,0,0,1)");
  mask.addColorStop(0.96, "rgba(0,0,0,1)");
  mask.addColorStop(0.99, "rgba(0,0,0,0)");
  mask.addColorStop(1, "rgba(0,0,0,0)");
  ctx.globalCompositeOperation = "destination-in";
  ctx.fillStyle = mask;
  ctx.fillRect(0, 0, size, size);
  return canvas.transferToImageBitmap();
}

/**
 * `.lb-glass` and `.lb-coat`: the highlight, the far glint and the
 * vignette, the dark rim, and the coating's violet, teal and amber glints on
 * a ring (84 % to 99 % of the glass) drawn over them (the mockup screens
 * them over the picture; at their strength the difference cannot be seen,
 * and the portal keeps no blend surface).
 */
function paintGlass(scale: number, make: typeof surface): ImageBitmap {
  const size = 2 * RIN;
  const { canvas, ctx } = make(size * scale, size * scale);
  ctx.scale(scale, scale);
  const c = RIN;
  ctx.beginPath();
  ctx.arc(c, c, RIN, 0, Math.PI * 2);
  ctx.clip();
  const ellipse = (rx: number, ry: number, x: number, y: number, stops: Stops) => {
    ctx.save();
    ctx.translate(x * size, y * size);
    ctx.scale(rx * size, ry * size);
    const gradient = ctx.createRadialGradient(0, 0, 0, 0, 0, 1);
    for (const [at, colour] of stops) gradient.addColorStop(at, colour);
    ctx.fillStyle = gradient;
    ctx.fillRect(-4, -4, 8, 8);
    ctx.restore();
  };
  ellipse(0.56, 0.4, 0.33, 0.2, [
    [0, "rgba(255,255,255,.24)"],
    [0.72, "rgba(255,255,255,0)"],
    [1, "rgba(255,255,255,0)"],
  ]);
  ellipse(0.34, 0.24, 0.72, 0.84, [
    [0, "rgba(255,255,255,.09)"],
    [0.7, "rgba(255,255,255,0)"],
    [1, "rgba(255,255,255,0)"],
  ]);
  const vignette = ctx.createRadialGradient(c, c, 0, c, c, RIN);
  vignette.addColorStop(0.8, "rgba(0,0,0,0)");
  vignette.addColorStop(1, "rgba(0,0,0,.34)");
  ctx.fillStyle = vignette;
  ctx.fillRect(0, 0, size, size);
  // `inset 0 0 26px rgba(0,0,0,.42)` and `inset 0 0 0 1.5px rgba(0,0,0,.6)`.
  const inner = ctx.createRadialGradient(c, c, RIN - 26, c, c, RIN);
  inner.addColorStop(0, "rgba(0,0,0,0)");
  inner.addColorStop(1, "rgba(0,0,0,.42)");
  ctx.fillStyle = inner;
  ctx.fillRect(0, 0, size, size);
  strokeCircle(ctx, c, c, RIN - 0.75, 1.5, "rgba(0,0,0,.6)");
  const coat = paintCoat(scale, make);
  try {
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.globalAlpha = 0.9;
    ctx.drawImage(coat, 0, 0);
  } finally {
    coat.close();
  }
  return canvas.transferToImageBitmap();
}

function paint(kind: LensTextureKind, scale: number): ImageBitmap {
  const scratch = createBakeSurfaceScope(surface);
  try {
    switch (kind) {
      case "lens-barrel":
        return paintBarrel(scale, scratch.surface);
      case "lens-blade":
        return paintBlade(scale, false, scratch.surface);
      case "lens-blade-alt":
        return paintBlade(scale, true, scratch.surface);
      case "lens-glass":
        return paintGlass(scale, scratch.surface);
    }
  } finally {
    scratch.close();
  }
}

export const BARREL_KINDS: readonly LensTextureKind[] = ["lens-barrel", "lens-blade", "lens-blade-alt", "lens-glass"];

/** Bakes a texture now unless it is cached; returns its key. */
export function ensureLensTexture(kind: LensTextureKind, look: LookId, dpr: number, textures: TextureCache): string {
  const key = lensTextureKey(kind, look, dpr);
  if (!textures.has(key)) textures.put(key, paint(kind, bakeScale(dpr)));
  return key;
}

/**
 * Every barrel texture of a look, one per idle callback while the pack's
 * shell is on screen. Returns the cancel (a look change, an unmount).
 */
export function bakeLensTexturesAtIdle(look: LookId, dpr: number, textures: TextureCache): () => void {
  let cancel: () => void = () => undefined;
  const queue = BARREL_KINDS.filter((kind) => !textures.has(lensTextureKey(kind, look, dpr)));
  // Each step waits for idle time in a quiet app (no portal, no switch).
  const step = (deadline: IdleDeadline) => {
    const kind = queue.shift();
    if (kind === undefined) return;
    if (deadline.timeRemaining() >= 8 || deadline.didTimeout) ensureLensTexture(kind, look, dpr, textures);
    else queue.unshift(kind);
    if (queue.length > 0) cancel = requestQuietIdle(step);
  };
  if (queue.length > 0) cancel = requestQuietIdle(step);
  return () => cancel();
}

// ---------------------------------------------------------------------------
// The engraved barrel (per portal).

/** The engraving's ring radius and type (`.lb-engrave`: Bahnschrift 600, 15 px; the 80 % stretch renders the 87.5 % instance). */
const ENGRAVE_R = 422;
const ENGRAVE_FONT = '600 semi-condensed 15px "Hub Bahnschrift", "Bahnschrift", "Segoe UI", sans-serif';
/** The engraving's turn at the pass, where it is read (the mockup's `-18 + turn * 0.6` at 52 %). */
export const ENGRAVE_TURN_DEG = -18 + 38 * 0.6;

/**
 * The barrel with the destination's facts engraved around its ring, in a
 * canvas of the portal's own (`size` in the barrel's units): the cached
 * barrel drawn once, then the text set in capitals, twice, spaced to fill
 * the circle exactly (the mockup's `textLength` 2 pi 422 and
 * `lengthAdjust: spacing`), turned as at the pass. Empty when the barrel is
 * not cached.
 */
export function engravedBarrel(
  doc: Document,
  text: string,
  barrelKey: string,
  textures: TextureCache,
  size: { w: number; h: number; x: number; y: number },
): HTMLCanvasElement {
  const canvas = doc.createElement("canvas");
  canvas.dataset.part = "barrel";
  syncAnatomy(canvas);
  canvas.style.position = "absolute";
  canvas.style.left = `${size.x}px`;
  canvas.style.top = `${size.y}px`;
  canvas.style.width = `${size.w}px`;
  canvas.style.height = `${size.h}px`;
  canvas.style.transformOrigin = "0 0";
  const bitmap = textures.get(barrelKey);
  if (bitmap === null) return canvas;
  canvas.width = bitmap.width;
  canvas.height = bitmap.height;
  const ctx = canvas.getContext("2d");
  if (ctx === null) return canvas;
  ctx.drawImage(bitmap, 0, 0);
  const scale = bitmap.width / size.w;
  ctx.scale(scale, scale);
  ctx.translate(size.w / 2, size.h / 2);
  ctx.rotate((ENGRAVE_TURN_DEG * Math.PI) / 180);
  ctx.font = ENGRAVE_FONT;
  ctx.fillStyle = "#D8DBE0";
  ctx.textBaseline = "middle";
  ctx.textAlign = "center";
  const glyphs = [...(text + text)];
  const widths = glyphs.map((glyph) => ctx.measureText(glyph).width);
  const natural = widths.reduce((sum, width) => sum + width, 0);
  const gap = Math.max(0, (2 * Math.PI * ENGRAVE_R - natural) / glyphs.length);
  let along = 0;
  glyphs.forEach((glyph, index) => {
    const angle = (along + widths[index] / 2) / ENGRAVE_R;
    ctx.save();
    ctx.translate(ENGRAVE_R * Math.sin(angle), -ENGRAVE_R * Math.cos(angle));
    ctx.rotate(angle);
    ctx.fillText(glyph, 0, 0);
    ctx.restore();
    along += widths[index] + gap;
  });
  return canvas;
}

// ---------------------------------------------------------------------------
// The destination's picture.

/** The portal picture's CSS width at a window: the widest the camera shows (1.06 x the portal framing). */
export function portalPictureWidth(framingW: number, viewportW: number): number {
  return framingW * (viewportW / REF.w) * 1.06;
}

/** The picture's device scale: one device pixel per CSS pixel at most (memory, 5.5). */
function pictureScale(dpr: number): number {
  return Math.min(1, dpr);
}

export function portalPictureKey(place: PlaceRef, look: LookId, cssW: number, aspect: number, dpr: number, blur = false): string {
  const scale = pictureScale(dpr) * (blur ? 0.25 : 1);
  return textureKey({
    look,
    kind: blur ? "lens-portal-blur" : "lens-portal",
    placeKey: `${placeKey(place)}@${LENS_ART_VERSION}`,
    width: Math.round(cssW * scale),
    height: Math.round((cssW / aspect) * scale),
    dpr: scale,
  });
}

const pictureFlights = new Map<string, Promise<string | null>>();

/**
 * The destination at the portal's framing (`cssW` wide) and its blurred copy
 * (15 px, saturate 1.08, brightness 1.02; a quarter of the size): baked once
 * per place and window width, shared by concurrent Prepares. Resolves with
 * the sharp picture's key, or null when the place cannot be drawn.
 */
export function ensurePortalPicture(
  place: PlaceRef,
  look: LookId,
  cssW: number,
  aspect: number,
  dpr: number,
  textures: TextureCache,
): Promise<string | null> {
  const key = portalPictureKey(place, look, cssW, aspect, dpr);
  const blurKey = portalPictureKey(place, look, cssW, aspect, dpr, true);
  if (textures.has(key) && textures.has(blurKey)) return Promise.resolve(key);
  const running = pictureFlights.get(key);
  if (running !== undefined) return running;
  const scale = pictureScale(dpr);
  const width = Math.round(cssW * scale);
  const height = Math.round((cssW / aspect) * scale);
  const made = (async () => {
    const scratch = createBakeSurfaceScope(surface);
    let unadopted: ImageBitmap | null = null;
    let blur: ImageBitmap | null = null;
    try {
      const bitmap =
        place.kind === "catalog"
          ? await catalogBitmap(place.id,look, width, height)
          : await rasterizeSvg(sceneSvg(placeKey(place), { w: width, h: height }, { x: 0, y: 0, w: SCENE_W, h: SCENE_H }), width, height);
      unadopted = bitmap;
      const small = scratch.surface(width / 4, height / 4);
      small.ctx.filter = `blur(${((15 * scale) / 4).toFixed(2)}px) saturate(1.08) brightness(1.02)`;
      small.ctx.drawImage(bitmap, 0, 0, small.canvas.width, small.canvas.height);
      textures.put(key, bitmap);
      unadopted = null;
      blur = small.canvas.transferToImageBitmap();
      textures.put(blurKey, blur);
      blur = null;
      return key;
    } finally {
      scratch.close();
      unadopted?.close();
      blur?.close();
    }
  })()
    .catch(() => null)
    .finally(() => pictureFlights.delete(key));
  pictureFlights.set(key, made);
  return made;
}
