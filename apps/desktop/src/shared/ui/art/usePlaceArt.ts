// A place's picture in the active look (design-system 11.2, 11.6, 11.10).
// Thumbnails and portholes are a catalog image's small AVIF thumbnail, shown
// as `<img>`; a card wider than a thumbnail draws the full image itself
// (`useCatalogBackground`). A world is a window-sized bitmap in the texture
// cache, drawn by `textures.draw(key, ctx)`, with its glass copy under
// `worldKey(place, target, "world-glass")`; both are pinned while shown, and
// the place shown before stays pinned until the next change, so going back
// (a Space, Settings, the Space again) never bakes it again (0.0.1 test #54).
// A missing one is baked (from `hub-art-cache` when stored) and the hook
// updates when it lands. Every key carries its target (look, window size, pixel
// ratio), so a late bake for another target never shows.

import { useEffect, useRef, useSyncExternalStore } from "react";
import { useStore } from "zustand";

import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../theme/applyAppearance";
import { textures } from "../portal/textureCache";
import {
  normalizeWorldTarget,
  queueWorldBakes,
  windowSizeStore,
  worldKey,
  type WindowSize,
  type WorldTarget,
} from "../portal/worldBakeQueue";
import { catalogThumbnail } from "./catalogImages";

export type PlaceArtKind = "world" | "glass" | "thumb" | "porthole";

export type PlaceArt =
  | { status: "pending" }
  | { status: "url"; url: string }
  /** Draw with `textures.draw(key, ctx)`; the cache keeps the bitmap. */
  | { status: "bitmap"; key: string };

export interface PlaceArtInput {
  place: PlaceRef;
  kind: PlaceArtKind;
}

const PENDING: PlaceArt = { status: "pending" };

const SERVER_SIZE: WindowSize = { width: 0, height: 0 };
const noSubscription = () => () => undefined;

/**
 * The world for the window as it is now: the key follows the window size
 * (once a resize settles), the world and its glass copy are pinned against
 * eviction while shown, and either one missing is baked resident.
 */
function useWorld(place: PlaceRef, enabled: boolean, glass: boolean): PlaceArt {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const size = useSyncExternalStore(
    enabled ? windowSizeStore.subscribe : noSubscription,
    windowSizeStore.getSnapshot,
    () => SERVER_SIZE,
  );
  const target: WorldTarget = normalizeWorldTarget({ look, dpr, width: size.width, height: size.height });
  const key = enabled ? worldKey(place, target) : null;
  const glassKey = enabled ? worldKey(place, target, "world-glass") : null;
  const ready = useSyncExternalStore(
    textures.subscribe,
    () => key !== null && textures.get(key) !== null,
    () => false,
  );
  const glassReady = useSyncExternalStore(
    textures.subscribe,
    () => glassKey !== null && textures.get(glassKey) !== null,
    () => false,
  );
  // The place left keeps its pins while the window and look stay as they were.
  const previous = useRef<{ target: string; unpin(): void } | null>(null);
  const targetId = `${look}|${dpr}|${size.width}x${size.height}`;
  useEffect(() => {
    if (key === null || glassKey === null) return undefined;
    const unpinWorld = textures.pin(key);
    const unpinGlass = textures.pin(glassKey);
    if (previous.current !== null && previous.current.target !== targetId) {
      previous.current.unpin();
      previous.current = null;
    }
    return () => {
      previous.current?.unpin();
      previous.current = { target: targetId, unpin: () => { unpinWorld(); unpinGlass(); } };
    };
  }, [key, glassKey, targetId]);
  useEffect(() => () => {
    previous.current?.unpin();
    previous.current = null;
  }, []);
  const { width, height } = size;
  useEffect(() => {
    if (key === null || (ready && glassReady)) return;
    queueWorldBakes([place], { look, dpr, width, height });
  }, [key, place, ready, glassReady, look, dpr, width, height]);
  if (key === null) return PENDING;
  if (glass) return glassReady && glassKey !== null ? { status: "bitmap", key: glassKey } : PENDING;
  return ready ? { status: "bitmap", key } : PENDING;
}

export function usePlaceArt({ place, kind }: PlaceArtInput): PlaceArt {
  const isWorld = kind === "world" || kind === "glass";
  const world = useWorld(place, isWorld, kind === "glass");
  return isWorld ? world : { status: "url", url: catalogThumbnail(place.id) };
}
