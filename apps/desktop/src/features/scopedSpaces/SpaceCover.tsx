import { useRef } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { useDecor } from "../../shared/theme/decorSlots";
import { useCatalogBackground } from "../../shared/ui/art/useCatalogBackground";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import { SpaceHeaderPhoto } from "./SpaceHeaderPhoto";

/**
 * A Space's cover across the top of its nav column (test 0.0.1 #143): the Space's picture over
 * the look's art of its place (picked by the Space id), which also stands for a Space without a
 * picture. The looks that draw a cover of their own in their Space header (Night Transit, Pixel
 * City, Relay) hide it.
 */
export function SpaceCover({ spaceId, code, place }: { spaceId: string; code: string; place: PlaceRef }) {
  const Mark = useDecor("SpaceMark");
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const art = useRef<HTMLSpanElement>(null);
  useCatalogBackground(art, place.id, dpr, true);
  return (
    <span ref={art} data-scope="space-nav" data-part="cover" data-catalog={place.id} aria-hidden="true"
      className="hub-has-scope hub-scope-space-nav hub-has-part hub-part-cover">
      {/* The Space's own mark, as the dock draws it: the art of a look whose place pictures are
          ink on ink (Threshold); the other looks hide it. */}
      <span data-scope="space-nav" data-part="cover-mark"
        className="hub-has-scope hub-scope-space-nav hub-has-part hub-part-cover-mark">
        <Mark spaceId={spaceId}>{code}</Mark>
      </span>
      <SpaceHeaderPhoto spaceId={spaceId} />
      <span data-scope="space-nav" data-part="cover-weave" aria-hidden="true"
        className="hub-has-scope hub-scope-space-nav hub-has-part hub-part-cover-weave" />
    </span>
  );
}
