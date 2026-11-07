import { useRef } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { useCatalogBackground } from "../../shared/ui/art/useCatalogBackground";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import { SpaceHeaderPhoto } from "./SpaceHeaderPhoto";

/**
 * A Space's cover across the top of its nav column (test 0.0.1 #143): the Space's picture over
 * the look's art of its place, which also stands for a Space without a picture. The looks that
 * draw a cover of their own in their Space header (Night Transit, Pixel City, Relay) hide it.
 */
export function SpaceCover({ spaceId, place }: { spaceId: string; place: PlaceRef }) {
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const art = useRef<HTMLSpanElement>(null);
  useCatalogBackground(art, place.id, dpr, true);
  return (
    <span ref={art} data-scope="space-nav" data-part="cover" data-catalog={place.id} aria-hidden="true"
      className="hub-has-scope hub-scope-space-nav hub-has-part hub-part-cover">
      <SpaceHeaderPhoto spaceId={spaceId} />
    </span>
  );
}
