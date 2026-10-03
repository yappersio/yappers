// A place's picture in the active look (design-system 11.2, 11.6, 11.10).
// Thumbnails and portholes are small art shown as `<img>`: a generated
// place's `renderThumb` as a cached `blob:` URL (portholes and lenses reuse
// the 256 px thumbnail), an artwork's sized WebP variant. A world is a
// window-sized bitmap in the texture cache, drawn by `textures.draw(key,
// ctx)`, with its glass copy under `worldKey(place, target, "world-glass")`;
// both are pinned while shown, a missing one is baked (from `hub-art-cache`
// when stored) and the hook updates when it lands. Every key carries its
// target (look, window size, pixel ratio), so a late bake for another target
// never shows.

import { useEffect, useState, useSyncExternalStore } from "react";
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
import { pictureKey } from "./artCache";
import { artworkVariantUrl } from "./artworks";
import { svgUrl } from "./artRaster";
import { derivePlace, placeKey } from "./placeModel";
import { pictureUrls, useActiveArtKit } from "./useAvatarArt";

export type PlaceArtKind = "world" | "thumb" | "porthole";

/** Thumbnails render at this edge; portholes and lenses reuse them (design-system 11.6). */
export const THUMB_PX = 256;

export type PlaceArt =
  | { status: "pending" }
  /** The active pack draws no art for this place (the default kit): show the surface. */
  | { status: "none" }
  | { status: "url"; url: string }
  /** Draw with `textures.draw(key, ctx)`; the cache keeps the bitmap. */
  | { status: "bitmap"; key: string };

export interface PlaceArtInput {
  place: PlaceRef;
  kind: PlaceArtKind;
  /** The CSS edge the picture is shown at (thumbnails and portholes); worlds fill the window. */
  size: number;
}

const PENDING: PlaceArt = { status: "pending" };
const NONE: PlaceArt = { status: "none" };

function useArtworkUrl(place: PlaceRef, kind: PlaceArtKind): PlaceArt {
  const id = place.kind === "artwork" && kind !== "world" ? place.id : null;
  const variant = kind === "porthole" ? "porthole" : "thumb";
  const [loaded, setLoaded] = useState<{ key: string; url: string } | null>(null);
  const key = id === null ? null : `${id}|${variant}`;
  useEffect(() => {
    if (id === null || key === null) return undefined;
    let current = true;
    void artworkVariantUrl(id, variant).then(
      (url) => {
        if (current) setLoaded({ key, url });
      },
      () => undefined,
    );
    return () => {
      current = false;
    };
  }, [id, key, variant]);
  if (key === null) return NONE;
  return loaded !== null && loaded.key === key ? { status: "url", url: loaded.url } : PENDING;
}

const SERVER_SIZE: WindowSize = { width: 0, height: 0 };
const noSubscription = () => () => undefined;

/**
 * The world for the window as it is now: the key follows the window size
 * (once a resize settles), the world and its glass copy are pinned against
 * eviction while shown, and either one missing is baked resident.
 */
function useWorld(place: PlaceRef, enabled: boolean): PlaceArt {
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
  useEffect(() => {
    if (key === null || glassKey === null) return undefined;
    const unpinWorld = textures.pin(key);
    const unpinGlass = textures.pin(glassKey);
    return () => {
      unpinWorld();
      unpinGlass();
    };
  }, [key, glassKey]);
  const { width, height } = size;
  useEffect(() => {
    if (key === null || (ready && glassReady)) return;
    queueWorldBakes([place], { look, dpr, width, height }, "resident");
  }, [key, place, ready, glassReady, look, dpr, width, height]);
  if (key === null) return NONE;
  return ready ? { status: "bitmap", key } : PENDING;
}

export function usePlaceArt({ place, kind, size }: PlaceArtInput): PlaceArt {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const kit = useActiveArtKit();
  const artwork = useArtworkUrl(place, kind);
  const world = useWorld(place, kind === "world" && (place.kind === "artwork" || kit !== null));
  if (place.kind === "artwork") return kind === "world" ? world : artwork;
  if (kit === null) return NONE;
  if (kind === "world") return world;
  const px = Math.max(THUMB_PX, Math.round(size));
  const url = pictureUrls.get(pictureKey(look, "thumb", placeKey(place), px), () =>
    svgUrl(kit.renderThumb(derivePlace(place), look, px)),
  );
  return { status: "url", url };
}
