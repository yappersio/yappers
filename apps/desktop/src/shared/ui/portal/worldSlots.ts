// The world's A/B slots (design-system 5.3.1, 5.3.2 Settle). P2A's
// `WorldBackdrop` renders two slot elements and builds its `WorldHandle`
// with `createWorldHandle`: `slotA()` is the slot on screen, `slotB()` the
// one a portal fills with the destination world; `swap()` at Settle makes B
// the slot on screen. The handle is registered for the portal engine; until
// one is, the engine uses two detached slots, so directors never branch on
// a missing world.

import type { WorldHandle } from "../../theme/themePack";
import { portalStore } from "./portalStore";

/** A canceled local paint may retire its own back only before a portal takes ownership. */
export function retireCanceledSpare(world: WorldHandle, slot: HTMLElement, ownsPaint: () => boolean): boolean {
  if (portalStore.getState().phase !== "idle" || world.slotA() === slot || world.slotB() !== slot ||
    !ownsPaint() || world.clearSpare === undefined) return false;
  world.clearSpare(slot);
  return true;
}

/** `data-world-slot` on the slot elements: `front` is on screen, `back` is the destination. */
export const WORLD_SLOT_ATTRIBUTE = "data-world-slot";

export interface WorldHandleOptions {
  /** The bitmap of the world on screen (from the texture cache), when one is drawn. */
  bitmap?: () => ImageBitmap | null;
  /** Pack-specific fingerprint/paint invalidation and owned canvas release, after disposal. */
  clearSpare?: (slot: HTMLElement) => void;
  /**
   * Pauses and resumes the world's own loops. The drift is an ambient loop,
   * which the policy already holds through every portal, so these are only
   * for animations outside it; they must not read layout or style (they run
   * at Commit).
   */
  pause?: () => void;
  resume?: () => void;
}

/** A handle over two slot elements; the first one given starts on screen. */
export function createWorldHandle(
  slots: readonly [HTMLElement, HTMLElement],
  options: WorldHandleOptions = {},
): WorldHandle {
  let front = slots[0];
  let back = slots[1];
  front.setAttribute(WORLD_SLOT_ATTRIBUTE, "front");
  back.setAttribute(WORLD_SLOT_ATTRIBUTE, "back");
  return {
    slotA: () => front,
    slotB: () => back,
    swap() {
      [front, back] = [back, front];
      front.setAttribute(WORLD_SLOT_ATTRIBUTE, "front");
      back.setAttribute(WORLD_SLOT_ATTRIBUTE, "back");
    },
    clearSpare(retired = back) {
      if (retired !== back || retired === front) return;
      options.clearSpare?.(retired);
    },
    pause: () => options.pause?.(),
    resume: () => options.resume?.(),
    bitmap: () => options.bitmap?.() ?? null,
  };
}

let registered: WorldHandle | null = null;
let detached: WorldHandle | null = null;

/** P2A registers the world behind the shell; the returned function unregisters it. */
export function registerPortalWorld(handle: WorldHandle): () => void {
  registered = handle;
  return () => {
    if (registered === handle) registered = null;
  };
}

/** The registered world, or two detached slots when none is. */
export function getPortalWorld(): WorldHandle {
  if (registered !== null) return registered;
  detached ??= createWorldHandle([document.createElement("div"), document.createElement("div")]);
  return detached;
}
