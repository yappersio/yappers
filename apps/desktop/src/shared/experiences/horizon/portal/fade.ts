// Horizon's travel (0.0.1 test #124, decision 2026-11-07): a calm fade for every
// Space travel, the quick one and the handoff from onboarding. No art moves:
// phase A fades the old content out where it stands (and, for the handoff,
// the onboarding cover); at `coverAt` the route changes; phase B brings the
// new content in with a short rise and, when the place changes, fades the
// destination's world in over the old one as one layer (the back slot,
// painted at Prepare, which the engine swaps to the front at Settle). The
// arc's beacons glide to the new focus on their own. Transform and opacity
// only. Raw durations are allowed in this module (plan 6.6).

import { placesEqual } from "../../../../state/appearance/spaceArtStore";
import type { PortalContext, PortalDirector, PortalRequest, PreparedPortal } from "../../../theme/themePack";
import { choreograph, type Choreography, type LayerAnimation } from "../../../ui/motion/choreograph";
import { bakeHorizonWorld } from "../world";
import { EASE_OUT } from "./curves";
import { paintDestination, slotView, type SlotView } from "./layers";

/** The old content's fade, the route changing at its end. */
const OUT_MS = 120;
/** The new content's rise and the new world's fade. */
const IN_MS = 200;
const RISE_PX = 6;

/** The destination's back slot, painted; null when the place stays or no world stands behind. */
async function destinationSlot(req: PortalRequest, ctx: PortalContext): Promise<HTMLElement | null> {
  if (placesEqual(req.from.place, req.to.place)) return null;
  let view: SlotView;
  try {
    view = slotView(ctx.world.slotB());
  } catch {
    return null;
  }
  const { w: width, h: height, dpr } = ctx.viewport;
  const target = { look: ctx.look, width, height, dpr };
  const keys = await bakeHorizonWorld(req.to.place, ctx.textures, target).catch(() => null);
  if (keys === null || !ctx.root.isConnected) return null;
  await paintDestination(view, keys, ctx.textures, target);
  return view.slot;
}

function prepared(parts: HTMLElement[], cover: Element | null, world: HTMLElement | null): PreparedPortal {
  const phases: Choreography[] = [];
  const run = (layers: LayerAnimation[]) => {
    const phase = choreograph(layers, { hold: true });
    phases.push(phase);
    return phase.finished.catch(() => undefined);
  };
  const out = { duration: OUT_MS, easing: "ease-in" };
  const enter = { duration: IN_MS, easing: EASE_OUT };
  return {
    cover: () =>
      run(
        [...parts, ...(cover === null ? [] : [cover])].map((element) => ({
          element,
          keyframes: [{ opacity: 1 }, { opacity: 0 }],
          timing: out,
        })),
      ),
    reveal: () =>
      run([
        ...parts.map((element) => ({
          element,
          keyframes: [
            { opacity: 0, transform: `translateY(${RISE_PX}px)` },
            { opacity: 1, transform: "none" },
          ],
          timing: enter,
        })),
        ...(world === null
          ? []
          : [{ element: world, keyframes: [{ opacity: 0 }, { opacity: 1 }], timing: enter }]),
      ]),
    dispose: () => {
      for (const phase of phases) phase.cancel();
    },
  };
}

export const fadeTravel: PortalDirector = {
  duration: OUT_MS + IN_MS,
  coverAt: OUT_MS,
  revealAt: OUT_MS,
  async prepare(req, ctx) {
    const { nav, stage, context } = ctx.regions;
    const parts = [...nav.parts, ...stage.parts, ...context.parts];
    const cover =
      req.kind === "handoff"
        ? ctx.root.ownerDocument.querySelector('[data-scope="handoff"][data-part="cover"]')
        : null;
    return prepared(parts, cover, await destinationSlot(req, ctx));
  },
};
