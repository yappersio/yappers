// Horizon's world slots and portal layers (design-system 4.4, 5.3): the parts
// of a world slot the backdrop renders and a travel fades (the place, its
// atmosphere and limb, and the glass under each surface of the shell), how a
// travel's destination slot is painted, and the portal root's layers. Raw
// durations are allowed in this module (plan 6.6).

import type { TextureCache } from "../../../theme/themePack";
import { PORTAL_LAYER_ATTRIBUTE } from "../../../ui/portal/types";
import { frostShown, paintFrost, paintWorld, type FrostBox } from "../world";
import { syncAnatomy } from "../../../ui/anatomy";

/**
 * The shell's glass surfaces, each a pane of its own in every world slot: the
 * ornament, the three panels and the title strip's pills.
 */
export const GLASS_PANES = ["ornament", "nav", "stage", "context", "pills"] as const;
export type GlassPane = (typeof GLASS_PANES)[number];

/**
 * One glass surface under a region: the group placed under it, holding the
 * frost of the slot's world and the pane itself (the smoked tint, the
 * panel's shadow, the specular rim and the sheen).
 */
export interface PaneView {
  group: HTMLElement;
  frost: HTMLCanvasElement;
}

/** A world slot's parts (WorldBackdrop's `Slot`). */
export interface SlotView {
  slot: HTMLElement;
  place: HTMLCanvasElement;
  panes: Readonly<Record<GlassPane, PaneView>>;
}

function part<T extends Element>(slot: HTMLElement, selector: string): T {
  const element = slot.querySelector<T>(selector);
  if (element === null) throw new Error(`horizon world slot: missing ${selector}`);
  return element;
}

/** The parts of a slot the backdrop rendered. */
export function slotView(slot: HTMLElement): SlotView {
  const panes = {} as Record<GlassPane, PaneView>;
  for (const name of GLASS_PANES) {
    const group = part<HTMLElement>(slot, `[data-part="glass"][data-pane="${name}"]`);
    panes[name] = { group, frost: part<HTMLCanvasElement>(group, 'canvas[data-part="frost"]') };
  }
  return {
    slot,
    place: part<HTMLCanvasElement>(slot, '[data-scope="horizon-world"][data-part="place"]'),
    panes,
  };
}

/** A place change outside a travel (a Space to Home): the new world fades in (`--dur-base`). */
const WORLD_CROSSFADE_MS = 260;

export function crossfadeWorld(incoming: Element): Animation {
  return incoming.animate([{ opacity: 0 }, { opacity: 1 }], {
    duration: WORLD_CROSSFADE_MS,
    easing: "linear",
    fill: "forwards",
  });
}

// ---------------------------------------------------------------------------
// The destination slot, painted at Prepare while it is unseen.

/** A glass group's box as the backdrop last placed it (its inline style; no layout is read). */
function groupBox(group: HTMLElement): FrostBox | null {
  if (group.hidden) return null;
  const value = (name: "left" | "top" | "width" | "height") => Number.parseFloat(group.style[name]);
  const box = { x: value("left"), y: value("top"), w: value("width"), h: value("height") };
  return Object.values(box).every(Number.isFinite) ? box : null;
}

/**
 * Paints the destination slot: its world (a clone of the cached bitmap) and
 * under each glass surface the destination's frost. Nothing of it shows until
 * a travel fades it in.
 */
export async function paintDestination(
  destination: SlotView,
  keys: { world: string; glass: string },
  textures: TextureCache,
  target: { width: number; height: number; dpr: number },
): Promise<void> {
  for (const name of GLASS_PANES) {
    const { group, frost } = destination.panes[name];
    const box = groupBox(group);
    frostShown.delete(frost);
    frost.hidden = box === null || !paintFrost(frost, keys.glass, textures, box, target);
  }
  await paintWorld(destination.place, keys.world, textures);
}

// ---------------------------------------------------------------------------
// The portal root's layers.

/** A layer of a portal's root, built hidden (the engine shows and promotes it at Commit). */
export function portalLayer(doc: Document, part: string): HTMLDivElement {
  const layer = doc.createElement("div");
  layer.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
  layer.dataset.scope = "horizon-portal";
  layer.dataset.part = part;
  syncAnatomy(layer);
  layer.style.position = "absolute";
  layer.style.left = "0px";
  layer.style.top = "0px";
  layer.style.visibility = "hidden";
  return layer;
}
