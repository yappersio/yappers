// A place's Horizon world for the window as it is now (world.ts), for the
// stages that show it outside the shell's backdrop (onboarding, the Home
// hero): the texture key follows the look, the pixel ratio and the window
// size once a resize settles; the world is baked while it is missing and
// pinned while shown.

import { useEffect, useSyncExternalStore } from "react";
import { useStore } from "zustand";

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { textures } from "../../../ui/portal/textureCache";
import { windowSizeStore } from "../../../ui/portal/worldBakeQueue";
import { APEX_Y } from "../geometry";
import { bakeHorizonWorld, horizonKey } from "../world";

export interface WorldTexture {
  /** The world's texture key, or null while it bakes. */
  key: string | null;
  width: number;
  height: number;
  dpr: number;
}

export function useHorizonWorld(place: PlaceRef, apexY = APEX_Y): WorldTexture {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const { width, height } = useSyncExternalStore(
    windowSizeStore.subscribe,
    windowSizeStore.getSnapshot,
    windowSizeStore.getSnapshot,
  );
  const key = horizonKey("horizon-world", place, { look, dpr, width, height }, apexY);
  const ready = useSyncExternalStore(textures.subscribe, () => textures.has(key), () => false);
  useEffect(() => {
    const unpin = textures.pin(key);
    if (!textures.has(key)) {
      const target = { look, dpr, width, height };
      void bakeHorizonWorld(place, textures, target, apexY).catch(() => null);
    }
    return unpin;
  }, [apexY, dpr, height, key, look, place, width]);
  return { key: ready ? key : null, width, height, dpr };
}
