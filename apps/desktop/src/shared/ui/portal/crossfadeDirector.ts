// The crossfade director (design-system 5.3.2 Rapid travel, 5.3.6): the
// portal of `portals: "off"` and reduced motion, and the default until a
// pack ships its own. It follows the same two phases with opacity only:
// phase A fades the old regions and the world out while a centred
// destination caption (the Space's code and name, in the kicker and
// page-title roles) fades in, and holds there; phase B fades the caption out
// and the new regions and the destination world in. A late arrival holds on
// the caption, never on an empty frame. Raw durations are allowed in this
// module (plan 6.6).

import { placesEqual } from "../../../state/appearance/spaceArtStore";
import type { PortalContext, PortalDirector, PortalRequest, PreparedPortal } from "../../theme/themePack";
import { choreograph, type Choreography, type LayerAnimation } from "../motion/choreograph";
import { PORTAL_LAYER_ATTRIBUTE } from "./types";
import { syncAnatomy } from "../anatomy";

/** Each phase's fade (design-system 5.3.6). */
export const CROSSFADE_MS = 200;

export interface CrossfadeOptions {
  /** Each phase's length; the peer portal's reduced-motion crossfade uses 160. */
  fadeMs?: number;
  /**
   * Fades the stage only: no caption, no nav or context, no world (the peer
   * portal's reduced-motion variant, design-system 5.3.7).
   */
  stageOnly?: boolean;
}

function fade(element: Element, from: number, to: number, duration: number): LayerAnimation {
  return {
    element,
    keyframes: [{ opacity: from }, { opacity: to }],
    timing: { duration, easing: "linear" },
  };
}

function regionParts(ctx: PortalContext): HTMLElement[] {
  return [...ctx.regions.nav.parts, ...ctx.regions.stage.parts, ...ctx.regions.context.parts];
}

/** The centred destination caption, built hidden (`aria-hidden`: the route announces itself). */
export function buildCaption(doc: Document, to: PortalRequest["to"]): HTMLElement {
  const caption = doc.createElement("div");
  caption.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
  caption.setAttribute("aria-hidden", "true");
  caption.dataset.scope = "portal";
  caption.dataset.part = "caption";
  syncAnatomy(caption);
  if (to.code !== undefined) {
    const code = doc.createElement("span");
    code.dataset.part = "caption-code";
    syncAnatomy(code);
    code.dataset.type = "kicker";
    code.textContent = to.code;
    caption.append(code);
  }
  const label = doc.createElement("span");
  label.dataset.part = "caption-label";
  syncAnatomy(label);
  label.dataset.type = "page-title";
  label.dataset.truncate = "";
  label.textContent = to.label;
  caption.append(label);
  return caption;
}

export function createCrossfadeDirector(options: CrossfadeOptions = {}): PortalDirector {
  const ms = options.fadeMs ?? CROSSFADE_MS;
  return {
    duration: ms * 2,
    coverAt: ms,
    revealAt: ms,
    prepare(req, ctx): Promise<PreparedPortal> {
      const stageOnly = options.stageOnly === true;
      const caption = stageOnly ? null : buildCaption(ctx.root.ownerDocument, req.to);
      if (caption !== null) ctx.root.append(caption);
      const parts = stageOnly ? ctx.regions.stage.parts : regionParts(ctx);
      // The world fades only when the place changes; the engine then swaps the slots at Settle.
      const world =
        !stageOnly && !placesEqual(req.from.place, req.to.place)
          ? { outgoing: ctx.world.slotA(), incoming: ctx.world.slotB() }
          : null;
      const phases: Choreography[] = [];
      return Promise.resolve({
        async cover() {
          const phase = choreograph(
            [
              ...parts.map((part) => fade(part, 1, 0, ms)),
              // The incoming slot stays at its back-slot opacity 0 (portal.css); an
              // animation from 0 to 0 would change nothing and is not composited.
              ...(world === null ? [] : [fade(world.outgoing, 1, 0, ms)]),
              ...(caption === null ? [] : [fade(caption, 0, 1, ms)]),
            ],
            { hold: true },
          );
          phases.push(phase);
          await phase.finished;
        },
        async reveal() {
          const phase = choreograph(
            [
              ...parts.map((part) => fade(part, 0, 1, ms)),
              ...(world === null ? [] : [fade(world.incoming, 0, 1, ms)]),
              ...(caption === null ? [] : [fade(caption, 1, 0, ms)]),
            ],
            { hold: true },
          );
          phases.push(phase);
          await phase.finished;
        },
        dispose() {
          for (const phase of phases) phase.cancel();
          caption?.remove();
        },
      });
    },
  };
}
