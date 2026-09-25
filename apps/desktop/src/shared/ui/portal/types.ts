// The portal contract (design-system 5.3.1). The director interfaces are
// declared by P1A in `shared/theme/themePack.ts`, because every pack's
// `PortalKit` names them; this module re-exports them and adds the engine's
// own types. The services `EffectsWorker` and `TextureCache` are completed
// by declaration merging in `effectsClient.ts` and `textureCache.ts`.

export type {
  EffectsWorker,
  PortalContext,
  PortalDirector,
  PortalFacts,
  PortalKind,
  PortalKit,
  PortalRequest,
  PortalViewport,
  PreparedPortal,
  RegionTarget,
  SwitchAccent,
  SwitchAccentContext,
  TextureCache,
  WorldHandle,
} from "../../theme/themePack";

import type { PortalKind } from "../../theme/themePack";

/**
 * Where a portal is (design-system 5.3.2), exposed to script only: nothing
 * changes an attribute or class on `<html>` or the shell root for it.
 * `preparing` runs from `travel()` to Commit (it includes waiting for an
 * experience switch to settle); `cover` is phase A up to `coverAt`; `hold`
 * runs from the sanctioned `navigate()` to phase B; `reveal` is phase B;
 * `settle` is the idle-time cleanup after phase B's last frame.
 */
export type PortalPhase = "idle" | "preparing" | "cover" | "hold" | "reveal" | "settle";

/** Which director plays (design-system 5.3.6). */
export type PortalVariant = "full" | "quick" | "crossfade" | "instant";

export interface PortalState {
  phase: PortalPhase;
  kind: PortalKind | null;
  variant: PortalVariant | null;
  arrivalKey: string | null;
  /** A later travel request waits for Settle (only the newest is kept). */
  queued: boolean;
}

/** The region parts P2A registers (design-system 5.3.1, 5.3.9); measured at Prepare. */
export interface PortalRegionElements {
  /** The nav column's surface, header and content; never the footer. */
  nav: HTMLElement[];
  stage: HTMLElement;
  context: HTMLElement;
  chrome: HTMLElement;
  /** The live nav footer; the keep container's mirror sits at its rectangle. */
  footer: HTMLElement;
}

/**
 * The marker directors put on every layer they build in `PortalContext.root`
 * (`data-portal-layer`). Each `prepare()` call gets a root of its own, so
 * only the chosen preparation's layers are ever shown: layers are built with
 * `visibility: hidden` and no `will-change`; the engine shows and promotes
 * them at Commit, demotes them at Settle and removes an abandoned
 * preparation's root at once.
 */
export const PORTAL_LAYER_ATTRIBUTE = "data-portal-layer";
