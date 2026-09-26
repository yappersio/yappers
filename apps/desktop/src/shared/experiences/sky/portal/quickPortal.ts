// Open Sky's quick portal (design-system 4.1, 5.3.6: rapid travel, keyboard
// shortcuts, `portals: "quick"`, a Prepare that missed its 150 ms): the iris
// alone. Phase A: the old regions fade out by `coverAt` 140 while the iris
// opens from the activated window to cover the window by 300 (in-out cubic),
// its centre gliding to the focal point, the cloud rim following. Phase B
// (`revealAt` 300): the iris covers the window, so the live world under it,
// the destination, takes over from the lens at once, and the new regions
// rise 8 px by 480.
// No veil, rays, glow or card; it never waits for a bake it does not need.
// Raw durations are allowed in this module (plan 6.6).

import type { PortalContext, PortalDirector, PortalRequest, PreparedPortal } from "../../../theme/themePack";
import type { LayerAnimation } from "../../../ui/motion/choreograph";
import { bakeWorld, currentWorldTarget, worldKey } from "../../../ui/portal/worldBakeQueue";
import { RIM_SIZE, SKY_QUICK_TIMING, clamp01, ease, lerp } from "./curves";
import { ensureSkyTexture, skyTextureKey } from "./layers";
import {
  ABANDONED,
  buildIrisScene,
  lensContentTransformAt,
  lensTransformAt,
  preparedIris,
  revealLayers,
  ringTransformAt,
  sampled,
  type IrisScene,
  type PortalGeometry,
} from "./spacePortal";

/** The iris opens over this span of phase A. */
const OPEN_FROM = 60;
const OPEN_TO = SKY_QUICK_TIMING.revealAt;
const EASE_OUT_CUBIC = "cubic-bezier(0.33, 1, 0.68, 1)";
const EASE_STANDARD = "cubic-bezier(0.22, 1, 0.36, 1)";

function quickIris(t: number, geometry: PortalGeometry): { r: number; c: { x: number; y: number } } {
  const k = ease.inOutCubic(clamp01((t - OPEN_FROM) / (OPEN_TO - OPEN_FROM)));
  return {
    r: lerp(21 * geometry.kr, geometry.rEnd, k),
    c: { x: lerp(geometry.origin.x, geometry.focus.x, k), y: lerp(geometry.origin.y, geometry.focus.y, k) },
  };
}

/** Phase A of the quick portal (exported for the phase tests). */
export function quickPhaseA(scene: IrisScene, ctx: PortalContext): LayerAnimation[] {
  const { geometry } = scene;
  const regions = [...ctx.regions.nav.parts, ...ctx.regions.stage.parts, ...ctx.regions.context.parts].map(
    (element): LayerAnimation => ({
      element,
      keyframes: [{ opacity: 1 }, { opacity: 0 }],
      timing: { duration: SKY_QUICK_TIMING.coverAt, easing: EASE_OUT_CUBIC },
    }),
  );
  return [
    ...regions,
    { element: scene.lensFrame, keyframes: [{ opacity: 0 }, { opacity: 1 }], timing: { delay: OPEN_FROM, duration: 20, fill: "both" } },
    sampled(scene.lens, OPEN_FROM, OPEN_TO, (t) => {
      const { r, c } = quickIris(t, geometry);
      return { transform: lensTransformAt(r, c) };
    }),
    sampled(scene.lensContent, OPEN_FROM, OPEN_TO, (t) => {
      const { r, c } = quickIris(t, geometry);
      return { transform: lensContentTransformAt(r, c, 1) };
    }),
    sampled(scene.rim, OPEN_FROM, OPEN_TO, (t) => {
      const { r, c } = quickIris(t, geometry);
      return { transform: ringTransformAt(r, c, RIM_SIZE), opacity: clamp01((t - OPEN_FROM) / 40) };
    }),
    { element: scene.marker, keyframes: [{ opacity: 0 }, { opacity: 0 }], timing: { duration: SKY_QUICK_TIMING.coverAt } },
  ];
}

export const quickPortal: PortalDirector = {
  ...SKY_QUICK_TIMING,
  async prepare(req: PortalRequest, ctx: PortalContext): Promise<PreparedPortal> {
    // Never waits for a bake: what is cached shows, a missing destination is the lens's dim
    // overlay, and the bakes run on for the next travel.
    const target = currentWorldTarget();
    const destination = worldKey(req.to.place, target);
    const rim = skyTextureKey("sky-rim", ctx.look, ctx.viewport.dpr);
    if (ctx.textures.get(destination) === null) void bakeWorld(req.to.place, target, "resident").catch(() => null);
    if (ctx.textures.get(rim) === null) void ensureSkyTexture("sky-rim", ctx.look, ctx.viewport.dpr, ctx.textures).catch(() => null);
    const scene = await buildIrisScene(
      req,
      ctx,
      {
        look: ctx.look,
        dpr: ctx.viewport.dpr,
        destination: ctx.textures.get(destination) === null ? null : destination,
        blurred: null,
      },
      { full: false },
    );
    // Dropped while the clones were made: its detached layers go with the container.
    if (!ctx.root.isConnected) return ABANDONED;
    return preparedIris(req, ctx, scene, quickPhaseA(scene, ctx), () => quickPhaseB(scene, ctx));
  },
};

/** Phase B of the quick portal (exported for the phase tests). */
export function quickPhaseB(scene: IrisScene, ctx: PortalContext): LayerAnimation[] {
  return revealLayers(scene, ctx, {
    settleMs: 0,
    zoom: () => 1,
    rise: 8,
    riseScale: 1,
    revealMs: SKY_QUICK_TIMING.duration - SKY_QUICK_TIMING.revealAt,
    easing: EASE_STANDARD,
    stagger: { nav: 0, stage: 0, context: 0 },
  });
}
