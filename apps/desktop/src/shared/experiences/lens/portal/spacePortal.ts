// Aperture's Space portal, "Rack focus through the lens" (design-system
// 4.3; ported from the mockup's `portalApply(t, P)`, docs/design/mockups/
// lens/index.html "the portal"). Every layer is built hidden at Prepare
// from baked textures and animated with transform and opacity only, sampled
// from the mockup's pure functions of `t` (curves.ts) every 8 ms. The
// portal shows few layers (16 animate in phase A):
//
//   - the cover: the Space being left, defocused once at Prepare with the
//     veil and the bokeh drawn in (defocus.ts), in the frame colour past the
//     window's edges; it fades in over the live regions, which are never
//     animated, and steps back to 0.955;
//   - the lens assembly in its 1000-unit space: the engraved barrel (one
//     canvas), the iris (a round clip holding the destination's view -- two
//     rectangle clips, the blurred picture, the focus disc with the sharp
//     picture -- and the nine blades), the glass with its coating;
//   - the caption pill.
//
//   phase A (0 to `revealAt` 814, the mockup's phases a to c, then held)
//     a) the clicked lens's iris snaps shut (aperture 1.16 to 0.30);
//     b) the lens lifts off and grows towards the pass (log-space, 30 to
//        590 px of glass) while the Space being left racks out of focus
//        behind it, and the iris opens onto the destination, which racks
//        into focus from the centre (the sharp copy in a growing disc over
//        the blurred one); the caption names the way;
//     c) through: the glass grows past the window's edges, the iris opens
//        fully and the camera settles to a full-window cover x 1.06.
//   phase B (from `revealAt`, 286 ms, the mockup's phase d)
//     the full-window place contracts into the new channel header's window
//     (the view's two rectangle clips, the camera re-framing the landmark to
//     the window's framing) while the cover gives way to the new Space
//     around it; the picture gives way to the live window in its last 20 ms.
//
// The mockup's `inset(... round 24px * ed)` clip is a rectangle here (a
// non-uniform scale would stretch a rounded corner); its growing blur on the
// old UI is a crossfade into a picture blurred once; the engraving and the
// grip hold their turn (the grip's even ribs never showed it). Raw values
// are allowed in this module (plan 6.6).

import { experienceLensMessages as enLens } from "../../../../i18n/catalogs/en/experienceLens";
import { experienceLensMessages as trLens } from "../../../../i18n/catalogs/tr/experienceLens";
import type { PortalContext, PortalDirector, PortalRequest, PreparedPortal } from "../../../theme/themePack";
import { userTextLang } from "../../../theme/userTextLang";
import { CATALOG_SIZE } from "../../../ui/art/catalogModel";
import { choreograph, type Choreography, type LayerAnimation } from "../../../ui/motion/choreograph";
import { placeFramings } from "../art/renderPlace";
import { SCENE_H, SCENE_W, type PlaceFramings } from "../art/scenes";
import { acquireApertureBitmap } from "../decor/aperture";
import {
  BLADES,
  LENS_TIMING,
  PH,
  RIN,
  bladePose,
  captionPose,
  focusDisc,
  lensPose,
  oldOut,
  oldScale,
  passCamera,
  portalFrame,
  samples,
  seg,
  settleCamera,
  settleClip,
  smooth,
  type Camera,
  type LensPose,
  type PortalFrame,
  type SettleTarget,
} from "./curves";
import { DEFOCUS_MARGIN, defocusSnapshot } from "./defocus";
import {
  arrowGlyph,
  box,
  compose,
  local,
  matrix,
  miniLens,
  nameSpan,
  portalLayer,
  textureCanvas,
  translateScale,
  type Affine,
} from "./layers";
import {
  BARREL_MARGIN,
  BLADE_BOX,
  LENS_UNITS,
  TEXTURE_UNITS,
  engravedBarrel,
  ensureLensTexture,
  ensurePortalPicture,
  lensTextureKey,
  portalPictureKey,
  portalPictureWidth,
  type LensTextureKind,
} from "./textures";
import { syncAnatomy } from "../../../ui/anatomy";

/** One sample every this many ms. */
const SAMPLE_MS = 8;
/** The focus disc's own radius. */
const CLIP_R = 500;
/** The header window's box when none is on screen: 20 px in, 10 px down the sheet, 176 x 48. */
const WINDOW = { dx: 20, dy: 10, w: 176, h: 48 } as const;
/** The picture gives way to the live window over the portal's last stretch (fractions of the full portal). */
const HANDOVER = [0.982, 1] as const;
/** The cover gives way over this first part of phase d, while the view still covers the window. */
const COVER_OUT = 0.2;
/** The iris's box in the assembly: the glass, centred. */
const IRIS_AT = 500 - RIN;

// ---------------------------------------------------------------------------
// The scene.

export type LensVariant = "full" | "quick" | "handoff";

export interface LensScene {
  variant: LensVariant;
  frame: PortalFrame;
  framings: PlaceFramings;
  aspect: number;
  /** The picture canvases' CSS size (the camera's widest). */
  picture: { w: number; h: number };
  /** Where phase B contracts to (the new header window), or null to fade out. */
  settle: SettleTarget | null;
  /** The frame colour over the live regions, with the defocused Space (full and handoff). */
  cover: HTMLDivElement;
  /** The lens assembly (its layer is in `layers`). */
  lens: HTMLDivElement;
  barrel: HTMLCanvasElement;
  glass: HTMLCanvasElement;
  blades: HTMLCanvasElement[];
  /** The view inside the iris: two rectangle clips, the blurred picture, the focus disc and the sharp picture. */
  clipX: HTMLDivElement;
  clipY: HTMLDivElement;
  blur: HTMLCanvasElement;
  disc: HTMLDivElement;
  sharp: HTMLCanvasElement;
  /** The caption's pill (its layer is in `layers`). */
  caption: HTMLElement | null;
  /** Every layer in stacking order. */
  layers: HTMLElement[];
}

function zoomOf(ctx: PortalContext): number {
  const view = ctx.root.ownerDocument.defaultView;
  return view === null ? 1 : view.innerWidth / ctx.viewport.w;
}

function scaledRect(rect: DOMRect, zoom: number): { x: number; y: number; w: number; h: number } {
  return { x: rect.x / zoom, y: rect.y / zoom, w: rect.width / zoom, h: rect.height / zoom };
}

/**
 * The clicked lens's glass: its centre from the request's origin (the
 * item's rectangle) or, for a Prepare from focus, from the destination's
 * lens in the row (or the "+N" lens it hides behind); its diameter from the
 * lens's own layout box less its 2 px metal ring, so a lens lifted by the
 * hover (scale 1.07) opens the same glass.
 */
function lensOrigin(req: PortalRequest, ctx: PortalContext, zoom: number): { x: number; y: number; g: number } | null {
  const item = ctx.regions.chrome.querySelector<HTMLElement>(`[data-switcher-item="${CSS.escape(req.arrivalKey)}"]`);
  const shown =
    item !== null && item.closest("[data-overflow]") !== null ? ctx.regions.chrome.querySelector<HTMLElement>("[data-switcher-more]") : item;
  const rect = req.from.origin ?? shown?.getBoundingClientRect() ?? null;
  if (rect === null) return null;
  const r = scaledRect(rect, zoom);
  const size = shown !== null && shown.offsetWidth > 0 ? shown.offsetWidth : Math.min(r.w, r.h);
  return { x: r.x + r.w / 2, y: r.y + r.h / 2, g: Math.max(8, size - 4) };
}

/** The new header window: where the one on screen is, else where the sheet puts it. */
function headerWindow(ctx: PortalContext, zoom: number): SettleTarget["win"] {
  for (const part of ctx.regions.stage.parts) {
    const window = part.querySelector('[data-scope="channel-header"][data-part="place"]');
    if (window !== null) return scaledRect(window.getBoundingClientRect(), zoom);
  }
  const sheet = scaledRect(ctx.regions.stage.rect, zoom);
  return { x: sheet.x + WINDOW.dx, y: sheet.y + WINDOW.dy, w: WINDOW.w, h: WINDOW.h };
}

/** The engraving: the destination's name and the facts the backend reported, in capitals. */
export function engravingText(req: PortalRequest, lang: "en" | "tr"): string {
  const text = (lang === "tr" ? trLens : enLens).portal;
  const facts = req.to.facts ?? {};
  const parts = [req.to.label.toLocaleUpperCase(userTextLang(req.to.label) ?? lang)];
  if (facts.members !== undefined) parts.push(text.members(facts.members));
  if (facts.channels !== undefined) parts.push(text.channels(facts.channels));
  parts.push(text.encrypted);
  if (req.to.code !== undefined && req.to.code.length > 0) parts.push(text.id(req.to.code));
  const separator = "\u2002\u00b7\u2002";
  return parts.map((part, index) => (index === 0 ? part : part.toLocaleUpperCase(lang))).join(separator) + separator;
}

function uiLang(doc: Document): "en" | "tr" {
  return doc.documentElement.lang.toLowerCase().startsWith("tr") ? "tr" : "en";
}

/** The caption pill (`.p-caption`): from, the arrow, to, and the members when reported. */
export async function captionLayer(doc: Document, req: PortalRequest, dpr: number): Promise<HTMLDivElement> {
  const layer = portalLayer(doc, "caption");
  const text = (uiLang(doc) === "tr" ? trLens : enLens).portal;
  const lensOf = async (place: PortalRequest["to"]["place"]) => {
    const framings = placeFramings(place);
    const lease = acquireApertureBitmap(place, 17, 17, framings.lens.k * 17, framings.lens.f, dpr);
    let owned: ImageBitmap | null = null;
    try {
      owned = await lease.borrow((bitmap) => createImageBitmap(bitmap)).catch(() => null);
      return miniLens(doc, owned);
    } finally {
      owned?.close();
      lease.release();
    }
  };
  const [fromLens, toLens] = await Promise.all([lensOf(req.from.place), lensOf(req.to.place)]);
  const pill = doc.createElement("div");
  pill.dataset.part = "pill";
  syncAnatomy(pill);
  const from = doc.createElement("span");
  from.dataset.part = "from";
  syncAnatomy(from);
  from.append(fromLens, nameSpan(doc, req.from.label));
  const to = doc.createElement("span");
  to.dataset.part = "to";
  syncAnatomy(to);
  to.append(toLens, nameSpan(doc, req.to.label));
  pill.append(from, arrowGlyph(doc), to);
  if (req.to.facts?.members !== undefined) {
    const meta = doc.createElement("span");
    meta.dataset.part = "meta";
    syncAnatomy(meta);
    meta.textContent = text.members(req.to.facts.members);
    pill.append(meta);
  }
  layer.append(pill);
  return layer;
}

export interface SceneOptions {
  variant: LensVariant;
  /** Wait for the destination's picture and the barrel (a full portal); else show what is cached. */
  wait: boolean;
}

/** The frame colour as an `r,g,b` triple (the veil's), from a computed colour. */
function rgbTriple(colour: string): string {
  const match = /rgba?\(([^)]+)\)/.exec(colour);
  if (match === null) return "239,238,234";
  return match[1].split(/[\s,/]+/).filter((part) => part.length > 0).slice(0, 3).join(",");
}

/** Builds the scene's layers hidden in the preparation's root. */
export async function buildLensScene(req: PortalRequest, ctx: PortalContext, options: SceneOptions): Promise<LensScene> {
  const doc = ctx.root.ownerDocument;
  const { look, viewport } = ctx;
  const zoom = zoomOf(ctx);
  const frame = portalFrame(viewport.w, viewport.h, lensOrigin(req, ctx, zoom));
  const framings = placeFramings(req.to.place);
  const aspect = req.to.place.kind === "catalog" ? CATALOG_SIZE.w / CATALOG_SIZE.h : SCENE_W / SCENE_H;
  const picture = { w: portalPictureWidth(framings.portal.W, viewport.w), h: 0 };
  picture.h = picture.w / aspect;
  const settle: SettleTarget | null = options.variant === "full" ? { win: headerWindow(ctx, zoom), camera: framings.win } : null;

  // Textures: the barrel's parts are baked at idle by the shell; a missing one is baked now.
  const kinds: LensTextureKind[] = ["lens-barrel", "lens-blade", "lens-blade-alt", "lens-glass"];
  const key = (kind: LensTextureKind) =>
    options.wait ? ensureLensTexture(kind, look, viewport.dpr, ctx.textures) : lensTextureKey(kind, look, viewport.dpr);
  const keys = Object.fromEntries(kinds.map((kind) => [kind, key(kind)])) as Record<LensTextureKind, string>;
  const pictureRun = ensurePortalPicture(req.to.place, look, picture.w, aspect, viewport.dpr, ctx.textures);
  const sharpKey = options.wait ? await pictureRun : portalPictureKey(req.to.place, look, picture.w, aspect, viewport.dpr);
  const blurKey = portalPictureKey(req.to.place, look, picture.w, aspect, viewport.dpr, true);
  const have = (textureKey: string | null) => (textureKey !== null && ctx.textures.has(textureKey) ? textureKey : null);

  // The cover: the frame colour past the window's edges, stepping back about (0.5 W, 0.46 H).
  const frameColour = getComputedStyle(ctx.root).getPropertyValue("--hub-bg-window").trim() || "#efeeea";
  const cover = portalLayer(doc, "cover");
  const mx = DEFOCUS_MARGIN * viewport.w;
  const my = DEFOCUS_MARGIN * viewport.h;
  cover.style.inset = "auto";
  cover.style.left = `${-mx}px`;
  cover.style.top = `${-my}px`;
  cover.style.width = `${viewport.w + 2 * mx}px`;
  cover.style.height = `${viewport.h + 2 * my}px`;
  cover.style.transformOrigin = `${mx + viewport.w / 2}px ${my + 0.46 * viewport.h}px`;
  cover.style.background = frameColour;
  if (options.variant !== "quick") {
    const roots = [...ctx.regions.nav.parts, ...ctx.regions.stage.parts, ctx.regions.chrome];
    const defocus = defocusSnapshot(doc, roots, frameColour, rgbTriple(getComputedStyle(cover).backgroundColor), viewport, zoom);
    defocus.dataset.part = "defocus";
    syncAnatomy(defocus);
    defocus.style.width = "100%";
    defocus.style.height = "100%";
    cover.append(defocus);
  }

  const [blur, sharp, glass, caption] = await Promise.all([
    textureCanvas(doc, "blur", have(blurKey), ctx.textures, picture),
    textureCanvas(doc, "sharp", have(sharpKey), ctx.textures, picture),
    textureCanvas(doc, "glass", have(keys["lens-glass"]), ctx.textures, { w: 2 * RIN, h: 2 * RIN, x: IRIS_AT, y: IRIS_AT }),
    options.variant === "full" ? captionLayer(doc, req, viewport.dpr) : null,
  ]);
  const blades = await Promise.all(
    Array.from({ length: BLADES }, (_, index) =>
      textureCanvas(doc, "blade", have(keys[index % 2 === 0 ? "lens-blade-alt" : "lens-blade"]), ctx.textures, BLADE_BOX),
    ),
  );
  const barrel = engravedBarrel(doc, engravingText(req, uiLang(doc)), keys["lens-barrel"], ctx.textures, {
    w: TEXTURE_UNITS["lens-barrel"].w,
    h: TEXTURE_UNITS["lens-barrel"].h,
    x: -BARREL_MARGIN,
    y: -BARREL_MARGIN,
  });

  // The lens assembly: the barrel, the iris (the view under the blades), the glass.
  const lensLayer = portalLayer(doc, "lens");
  const lens = box(doc, "assembly", LENS_UNITS, LENS_UNITS);
  const iris = box(doc, "iris", 2 * RIN, 2 * RIN, IRIS_AT, IRIS_AT);
  const clipX = box(doc, "clip-x", 2 * RIN, 2 * RIN);
  const clipY = box(doc, "clip-y", 2 * RIN, 2 * RIN);
  const disc = box(doc, "disc", 2 * CLIP_R, 2 * CLIP_R);
  disc.append(sharp);
  clipY.append(blur, disc);
  clipX.append(clipY);
  iris.append(clipX, ...blades);
  lens.append(barrel, iris, glass);
  lensLayer.append(lens);

  const layers = [cover, lensLayer, caption].filter((layer): layer is HTMLDivElement => layer !== null);
  for (const layer of layers) ctx.root.append(layer);
  const pill = caption?.firstElementChild;
  return {
    variant: options.variant,
    frame,
    framings,
    aspect,
    picture,
    settle,
    cover,
    lens,
    barrel,
    glass,
    blades,
    clipX,
    clipY,
    blur,
    disc,
    sharp,
    caption: pill instanceof HTMLElement ? pill : null,
    layers,
  };
}

// ---------------------------------------------------------------------------
// Poses.

/** The assembly on screen: the barrel's 1000 units scaled to the glass's diameter about its centre. */
function lensAffine(pose: LensPose): Affine {
  const s = pose.g / (2 * RIN);
  return translateScale(pose.cx - 500 * s, pose.cy - 500 * s, s);
}

export function lensTransform(pose: LensPose): string {
  return matrix(lensAffine(pose));
}

/** The iris box on screen. */
function irisAffine(pose: LensPose): Affine {
  return compose(lensAffine(pose), translateScale(IRIS_AT, IRIS_AT, 1));
}

/** The destination picture's on-screen transform for a camera. */
function cameraAffine(camera: Camera, scene: LensScene): Affine {
  const H = camera.W / scene.aspect;
  return translateScale(camera.sx - camera.f[0] * camera.W, camera.sy - camera.f[1] * H, camera.W / scene.picture.w);
}

/** A round clip of radius `r` about `(x, y)`, on screen. */
function roundClip(x: number, y: number, r: number): Affine {
  return translateScale(x - r, y - r, r / CLIP_R);
}

/** A round clip that covers the whole window around `(x, y)`. */
function coverClip(frame: PortalFrame, x: number, y: number): Affine {
  const r = Math.hypot(Math.max(x, frame.w - x), Math.max(y, frame.h - y)) * 1.05;
  return roundClip(x, y, r);
}

export interface ViewPose {
  clipX: string;
  clipY: string;
  blur: string;
  disc: string;
  sharp: string;
}

/** The view's own transforms, from the iris on screen and what each part must show there. */
function viewPose(iris: Affine, clips: { x: Affine; y: Affine } | null, disc: Affine, camera: Affine): ViewPose {
  const x = clips?.x ?? iris;
  const y = clips?.y ?? iris;
  return {
    clipX: matrix(local(iris, x)),
    clipY: matrix(local(x, y)),
    blur: matrix(local(y, camera)),
    disc: matrix(local(y, disc)),
    sharp: matrix(local(disc, camera)),
  };
}

/** The view through phases a to c at `t`, for a lens pose: the rectangle clips stay the iris's own box. */
export function passView(t: number, scene: LensScene, pose: LensPose): ViewPose {
  const camera = cameraAffine(passCamera(t, scene.frame, scene.framings, pose), scene);
  const focus = focusDisc(t, pose, scene.frame);
  const disc = focus === null ? coverClip(scene.frame, pose.cx, pose.cy) : roundClip(pose.cx, pose.cy, Math.max(0.01, focus.r + focus.feather / 2));
  return viewPose(irisAffine(pose), null, disc, camera);
}

/**
 * The view through phase d at `t`: the rectangle clips contract into the
 * header window (x first, then y; each spans the other axis three windows
 * wide), inside the iris held where the pass left it.
 */
export function settleView(t: number, scene: LensScene, settle: SettleTarget): ViewPose {
  const camera = cameraAffine(settleCamera(t, scene.frame, scene.framings, settle, scene.aspect), scene);
  const clip = settleClip(t, scene.frame, settle);
  const { w, h } = scene.frame;
  const side = 2 * RIN;
  const clips = {
    x: translateScale(clip.l, -h, (clip.r - clip.l) / side, (3 * h) / side),
    y: translateScale(-w, clip.t, (3 * w) / side, (clip.b - clip.t) / side),
  };
  const iris = irisAffine(lensPose(PH.d[0], scene.frame));
  return viewPose(iris, clips, coverClip(scene.frame, scene.frame.center.x, scene.frame.center.y), camera);
}

/** Blade `i`'s transform in the iris box (its apex at the opening's vertex, turned with it). */
export function bladeTransform(i: number, a: number): string {
  const { x, y, angle } = bladePose(i, a);
  const f = (value: number) => Math.round(value * 1000) / 1000;
  return `translate(${f(RIN + x)}px, ${f(RIN + y)}px) rotate(${f(angle)}rad) translate(${BLADE_BOX.left}px, ${BLADE_BOX.top}px)`;
}

// ---------------------------------------------------------------------------
// Keyframes.

/** Samples `[from, to]` ms into keyframes timed to play exactly over that span. */
export function sampled(element: Element, fromMs: number, toMs: number, frame: (ms: number) => Keyframe): LayerAnimation {
  const count = Math.max(2, Math.ceil((toMs - fromMs) / SAMPLE_MS) + 1);
  const times = samples(fromMs, toMs, count);
  return {
    element,
    keyframes: times.map((ms, index) => ({ ...frame(ms), offset: index / (count - 1) })),
    timing: { delay: fromMs, duration: Math.max(1, toMs - fromMs), easing: "linear", fill: "both" },
  };
}

function hidden(element: Element): LayerAnimation {
  return { element, keyframes: [{ opacity: 0 }, { opacity: 0 }], timing: { duration: 1, fill: "both" } };
}

/**
 * The lens and the view through the pass (the mockup's phases a to c),
 * sampled over `[0, endMs]` of a phase whose ms `tOf` maps onto the full
 * portal's progress (the quick portal runs the same pass compressed).
 */
export function passLayers(scene: LensScene, endMs: number, tOf: (ms: number) => number): LayerAnimation[] {
  const pose = (ms: number) => lensPose(tOf(ms), scene.frame);
  const view = (ms: number) => passView(tOf(ms), scene, pose(ms));
  const still = view(0);
  scene.clipX.style.transform = still.clipX;
  scene.clipY.style.transform = still.clipY;
  return [
    sampled(scene.lens, 0, endMs, (ms) => ({ transform: lensTransform(pose(ms)) })),
    sampled(scene.barrel, 0, endMs, (ms) => ({ opacity: pose(ms).barrel })),
    ...scene.blades.map((blade, index) => sampled(blade, 0, endMs, (ms) => ({ transform: bladeTransform(index, pose(ms).a) }))),
    sampled(scene.blur, 0, endMs, (ms) => ({ transform: view(ms).blur, opacity: tOf(ms) < PH.b[0] ? 0 : 1 })),
    sampled(scene.disc, 0, endMs, (ms) => ({ transform: view(ms).disc })),
    sampled(scene.sharp, 0, endMs, (ms) => ({ transform: view(ms).sharp })),
  ];
}

/** Phase A of the full portal and the handoff (exported for the phase tests). */
export function fullPhaseA(scene: LensScene): LayerAnimation[] {
  const { revealAt, coverAt, duration } = LENS_TIMING;
  const t = (ms: number) => ms / duration;
  // The cover's fade is first: its end resolves `cover()`. A crossfade reads as less blur than the
  // mockup's growing filter at the same share, so it runs half again as fast (whole by 30 %).
  const layers: LayerAnimation[] = [
    sampled(scene.cover, 0, coverAt, (ms) => ({ opacity: Math.min(1, 1.5 * oldOut(t(ms))) })),
    sampled(scene.cover, 0, revealAt, (ms) => ({ transform: `scale(${oldScale(t(ms)).toFixed(4)})` })),
    ...passLayers(scene, revealAt, t),
  ];
  if (scene.caption !== null) {
    layers.push(
      sampled(scene.caption, 0, revealAt, (ms) => {
        const pose = captionPose(t(ms));
        return { opacity: pose.opacity, transform: `translateY(${pose.y.toFixed(2)}px)` };
      }),
    );
  }
  return layers;
}

/**
 * Phase B of the full portal and the handoff (exported for the phase
 * tests): the mockup's phase d over its 286 ms, from phase B's own start.
 * The cover gives way while the view still covers the window; the view
 * contracts into the header window (or, with none, fades).
 */
export function fullPhaseB(scene: LensScene): LayerAnimation[] {
  const { revealAt, duration } = LENS_TIMING;
  const span = duration - revealAt;
  const t = (ms: number) => (revealAt + ms) / duration;
  const sd = (ms: number) => seg(t(ms), ...PH.d);
  const layers: LayerAnimation[] = [
    sampled(scene.cover, 0, span, (ms) => ({ opacity: 1 - smooth(0, COVER_OUT, sd(ms)) })),
    hidden(scene.blur),
    hidden(scene.barrel),
    hidden(scene.glass),
  ];
  const settle = scene.settle;
  if (settle !== null) {
    const view = (ms: number) => settleView(t(ms), scene, settle);
    layers.push(
      sampled(scene.clipX, 0, span, (ms) => ({ transform: view(ms).clipX })),
      sampled(scene.clipY, 0, span, (ms) => ({ transform: view(ms).clipY })),
      sampled(scene.disc, 0, span, (ms) => ({ transform: view(ms).disc })),
      sampled(scene.sharp, 0, span, (ms) => ({ transform: view(ms).sharp })),
      sampled(scene.lens, 0, span, (ms) => ({
        opacity: 1 - Math.min(1, Math.max(0, (t(ms) - HANDOVER[0]) / (HANDOVER[1] - HANDOVER[0]))),
      })),
    );
  } else {
    layers.push({
      element: scene.lens,
      keyframes: [{ opacity: 1 }, { opacity: 0 }],
      timing: { duration: span, easing: "cubic-bezier(0.33, 1, 0.68, 1)", fill: "both" },
    });
  }
  return layers;
}

// ---------------------------------------------------------------------------
// Running.

/** Runs a phase's layers with one start time; resolves when its first layer (or, with `whole`, every one) finishes. */
export async function runPhase(layers: LayerAnimation[], phases: Choreography[], whole: boolean): Promise<void> {
  const scene = choreograph(layers, { hold: true });
  phases.push(scene);
  await (whole || scene.animations.length === 0 ? scene.finished : scene.animations[0].finished);
}

/** What a preparation the engine dropped while it baked returns: it built nothing, so it runs nothing. */
export const ABANDONED: PreparedPortal = {
  cover: () => Promise.resolve(),
  reveal: () => Promise.resolve(),
  dispose: () => undefined,
};

/** Removes a scene's layers. */
export function discardScene(scene: LensScene): void {
  for (const layer of scene.layers) layer.remove();
}

/**
 * A prepared lens portal: the scene and phase A's keyframes exist; Commit
 * only starts them. Phase A's first layer ends at `coverAt`.
 */
export function preparedLens(scene: LensScene, phaseA: LayerAnimation[], phaseB: () => LayerAnimation[]): PreparedPortal {
  const phases: Choreography[] = [];
  return {
    cover: () => runPhase(phaseA, phases, false),
    reveal: () => runPhase(phaseB(), phases, true),
    dispose: () => {
      for (const phase of phases) phase.cancel();
      discardScene(scene);
    },
  };
}

export const spacePortal: PortalDirector = {
  ...LENS_TIMING,
  async prepare(req: PortalRequest, ctx: PortalContext): Promise<PreparedPortal> {
    const scene = await buildLensScene(req, ctx, { variant: "full", wait: true });
    if (!ctx.root.isConnected) {
      discardScene(scene);
      return ABANDONED;
    }
    return preparedLens(scene, fullPhaseA(scene), () => fullPhaseB(scene));
  },
};
