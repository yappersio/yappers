// The quick relay jump (design-system 4.6: `duration` 420, `coverAt` 60,
// `revealAt` 300): rapid travel and keyboard shortcuts. Phase A: the place
// hard-cuts to orange (0 to 60), the band sweeps from 40 with one easing and
// the duotone and colour windows follow it, holding at 300 with the arriving
// place in colour over the whole covered area; no HUD. Phase B: the lime
// duotone under the colour is dropped at once, the band completes (300 to
// 360), the colour window and the scrim fade and the regions fade in without
// stagger (300 to 420). Prepare never waits for bakes: worlds that are not
// resident show as dim stand-ins (5.3.2) and repaint if their bake lands.

import type { PortalContext, PortalDirector, PreparedPortal } from "../../../theme/themePack";
import { choreograph, type Choreography, type LayerAnimation } from "../../../ui/motion/choreograph";
import { bakeWorld, currentWorldTarget, worldKey } from "../../../ui/portal/worldBakeQueue";
import { EASE, QUICK_BAND, QUICK_COVER_AT, QUICK_MS, QUICK_REVEAL_AT } from "./curves";
import {
  bandMeasures,
  buildJumpLayers,
  jumpGeometry,
  pinTextures,
  readyWorld,
  type JumpGeometry,
  type JumpLayers,
  type SlidingWindow,
} from "./layers";
import { jumpText, paintLateBakes, placeCard } from "./spacePortal";

function sweep(element: Element, from: string, to: string, delay: number, duration: number, easing: string): LayerAnimation {
  return { element, keyframes: [{ transform: from }, { transform: to }], timing: { delay, duration, easing, fill: "backwards" } };
}

function fade(element: Element, from: number, to: number, duration: number, steps = false): LayerAnimation {
  return {
    element,
    keyframes: [{ opacity: from }, { opacity: to }],
    timing: { duration, easing: steps ? "steps(1, end)" : "linear", fill: "backwards" },
  };
}

/** Every band-driven layer between two band positions (fractions of `Wc`). */
function bandTravel(
  layers: JumpLayers,
  geometry: JumpGeometry,
  from: number,
  to: number,
  delay: number,
  duration: number,
  easing: string,
): LayerAnimation[] {
  const { bw, lag, slant } = bandMeasures(geometry);
  const at = (bx: number, offset: number) => bx * geometry.area.w + slant / 2 + offset;
  const windows: Array<[SlidingWindow, number]> = [
    [layers.src, 0],
    [layers.dduo, bw],
    [layers.dcol, bw + lag],
  ];
  return [
    ...windows.flatMap(([window, offset]) => [
      sweep(window.window, window.outer(at(from, offset)), window.outer(at(to, offset)), delay, duration, easing),
      sweep(window.content, window.inner(at(from, offset)), window.inner(at(to, offset)), delay, duration, easing),
    ]),
    sweep(layers.bandGroup, `translateX(${at(from, 0)}px)`, `translateX(${at(to, 0)}px)`, delay, duration, easing),
  ];
}

/** Phase A of the quick jump; the scrim (the first layer) ends at `coverAt`. */
export function quickPhaseA(layers: JumpLayers, geometry: JumpGeometry): LayerAnimation[] {
  return [
    fade(layers.scrim, 0, 1, QUICK_COVER_AT),
    fade(layers.srcDuo, 0, 1, QUICK_COVER_AT, true),
    // The opaque duotone covers the colour from then on: it goes in the same frame.
    fade(layers.srcColour, 1, 0, QUICK_COVER_AT, true),
    ...bandTravel(layers, geometry, QUICK_BAND.from, QUICK_BAND.hold, QUICK_BAND.start, QUICK_REVEAL_AT - QUICK_BAND.start, EASE.quick),
  ];
}

/**
 * Phase B of the quick jump, from its own start. At its last frame every
 * covering layer is transparent or outside the area.
 */
export function quickPhaseB(layers: JumpLayers, geometry: JumpGeometry, regions: readonly Element[]): LayerAnimation[] {
  const B = QUICK_MS - QUICK_REVEAL_AT;
  return [
    // The colour covers the whole area at the hold: the lime under it goes before anything fades.
    fade(layers.dduo.window, 0, 0, 1, true),
    ...bandTravel(layers, geometry, QUICK_BAND.hold, QUICK_BAND.to, 0, QUICK_BAND.finish, "linear"),
    fade(layers.dcol.window, 1, 0, B),
    fade(layers.scrim, 1, 0, B),
    ...regions.map((part) => fade(part, 0, 1, B)),
  ];
}

export const quickPortal: PortalDirector = {
  duration: QUICK_MS,
  coverAt: QUICK_COVER_AT,
  revealAt: QUICK_REVEAL_AT,
  prepare(req, ctx: PortalContext): Promise<PreparedPortal> {
    const target = currentWorldTarget();
    const keys = [worldKey(req.from.place, target), worldKey(req.to.place, target)];
    const ready = keys.map(readyWorld);
    const places = [req.from.place, req.to.place];
    const bakes = ready.map((key, index) => (key === null ? bakeWorld(places[index], target).catch(() => null) : null));
    const unpin = pinTextures(ready);
    const geometry = jumpGeometry(ctx, placeCard(ctx));
    const layers = buildJumpLayers(ctx.root, geometry, ready[0], ready[1], jumpText(req), {
      quick: true,
      srcSlices: [],
      dstSlices: [],
      blocks: [],
      slashes: [],
      grain: null,
      reducedMotion: ctx.reducedMotion,
    });
    const stopLate = paintLateBakes(layers, bakes, ready);
    const regions = [...ctx.regions.nav.parts, ...ctx.regions.stage.parts, ...ctx.regions.context.parts];
    const phases: Choreography[] = [];
    return Promise.resolve({
      async cover() {
        const phase = choreograph(quickPhaseA(layers, geometry), { hold: true });
        phases.push(phase);
        await phase.animations[0].finished;
      },
      async reveal() {
        const phase = choreograph(quickPhaseB(layers, geometry, regions), { hold: true });
        phases.push(phase);
        await phase.finished;
      },
      dispose() {
        stopLate();
        for (const phase of phases) phase.cancel();
        layers.stage.remove();
        unpin();
      },
    });
  },
};
