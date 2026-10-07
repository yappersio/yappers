// Open Sky onboarding uses its iris transition between the two fixed catalog images.
import type { PortalContext, PortalDirector, PortalRequest, PreparedPortal } from "../../../theme/themePack";
import type { LayerAnimation } from "../../../ui/motion/choreograph";
import { RIM_SIZE, SKY_HANDOFF_TIMING, clamp01, ease, hermite, IRIS_KEYS, lerp, veilX } from "./curves";
import {
  ABANDONED,
  buildIrisScene,
  lensContentTransformAt,
  lensTransformAt,
  preparedIris,
  revealLayers,
  ringTransformAt,
  sampled,
  sceneTextures,
  type IrisScene,
  type PortalGeometry,
} from "./spacePortal";
import { syncAnatomy } from "../../../ui/anatomy";

const { coverAt, revealAt, duration } = SKY_HANDOFF_TIMING;
/** The iris opens over this span. */
const IRIS_FROM = 400;
const IRIS_TO = 1_400;
const SPRING_SOFT =
  "linear(0, 0.0694, 0.2212, 0.3965, 0.5618, 0.7015, 0.8104, 0.8901, 0.9447, 0.9796, 1.0001, 1.0106, 1.0147, 1.0149, 1.0132, 1.0107, 1.008, 1.0057, 1.0038, 1.0023, 1.0013, 1.0006, 1.0002, 0.9999, 1)";
const EASE_OUT_CUBIC = "cubic-bezier(0.33, 1, 0.68, 1)";

function handoffIris(t: number, geometry: PortalGeometry): { r: number; c: { x: number; y: number } } {
  const q = clamp01((t - IRIS_FROM) / (IRIS_TO - IRIS_FROM));
  const glide = ease.inOutCubic(clamp01(q / 0.5));
  return {
    r: hermite(IRIS_KEYS, q) * geometry.kr,
    c: { x: lerp(geometry.origin.x, geometry.focus.x, glide), y: lerp(geometry.origin.y, geometry.focus.y, glide) },
  };
}

/** The veil at `t` of the handoff: the full portal's ride-in compressed into the first 400 ms, then its drift. */
function handoffVeilX(t: number): number {
  const rideIn = 462;
  return t <= coverAt ? veilX((t / coverAt) * rideIn) : veilX(rideIn + ((t - coverAt) / (revealAt - coverAt)) * (814 - rideIn));
}

/** Phase A of the handoff (exported for the phase tests). */
export function handoffPhaseA(scene: IrisScene, ctx: PortalContext, cue: HTMLElement): LayerAnimation[] {
  const { geometry } = scene;
  const regions = [...ctx.regions.nav.parts, ...ctx.regions.stage.parts, ...ctx.regions.context.parts].map(
    (element): LayerAnimation => ({
      element,
      keyframes: [
        { opacity: 1, transform: "translateY(0)" },
        { opacity: 0, transform: `translateY(${Math.round(14 * geometry.ky)}px)` },
      ],
      timing: { duration: coverAt, easing: EASE_OUT_CUBIC },
    }),
  );
  const layers: LayerAnimation[] = [
    ...regions,
    { element: scene.lensFrame, keyframes: [{ opacity: 0 }, { opacity: 1 }], timing: { delay: IRIS_FROM, duration: 30, fill: "both" } },
    sampled(scene.lens, IRIS_FROM, IRIS_TO, (t) => {
      const { r, c } = handoffIris(t, geometry);
      return { transform: lensTransformAt(r, c) };
    }),
    sampled(scene.lensContent, IRIS_FROM, IRIS_TO, (t) => {
      const { r, c } = handoffIris(t, geometry);
      return { transform: lensContentTransformAt(r, c, 1) };
    }),
    sampled(scene.rim, IRIS_FROM, IRIS_TO, (t) => {
      const { r, c } = handoffIris(t, geometry);
      return { transform: ringTransformAt(r, c, RIM_SIZE), opacity: clamp01((t - IRIS_FROM) / 70) };
    }),
    { element: scene.marker, keyframes: [{ opacity: 0 }, { opacity: 0 }], timing: { duration: coverAt } },
    // The cue keeps phase A's existing iris timing.
    { element: cue, keyframes: [{ opacity: 0 }, { opacity: 0 }], timing: { duration: IRIS_FROM } },
  ];
  if (scene.veil !== null) {
    layers.push(sampled(scene.veil, 0, revealAt, (t) => ({ transform: `translateX(${Math.round(handoffVeilX(t) * geometry.kx)}px)` })));
  }
  return layers;
}

export const handoff: PortalDirector = {
  ...SKY_HANDOFF_TIMING,
  async prepare(req: PortalRequest, ctx: PortalContext): Promise<PreparedPortal> {
    const doc = ctx.root.ownerDocument;
    const textures = await sceneTextures(req, ctx, { full: false, veil: true });
    if (!ctx.root.isConnected) {
      return ABANDONED;
    }
    const scene = await buildIrisScene(req, ctx, textures, { full: false, veil: true });
    const cue = doc.createElement("div");
    cue.dataset.part = "cue";
    syncAnatomy(cue);
    cue.style.position = "absolute";
    cue.style.width = "0px";
    cue.style.height = "0px";
    ctx.root.append(cue);
    const layers = handoffPhaseA(scene, ctx, cue);
    const prepared = preparedIris(req,ctx,scene,layers,()=>handoffPhaseB(scene,ctx));
    return {
      cover: prepared.cover,
      reveal: prepared.reveal,
      dispose: () => {
          cue.remove();
        prepared.dispose();
      },
    };
  },
};

/** Phase B of the handoff (exported for the phase tests). */
export function handoffPhaseB(scene: IrisScene, ctx: PortalContext): LayerAnimation[] {
  return revealLayers(scene, ctx, {
    settleMs: 0,
    zoom: () => 1,
    rise: 26,
    riseScale: 0.985,
    revealMs: duration - revealAt,
    easing: SPRING_SOFT,
    stagger: { nav: 0, stage: 0, context: 0 },
  });
}
