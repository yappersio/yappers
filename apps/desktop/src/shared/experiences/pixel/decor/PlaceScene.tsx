import { anatomyProps } from "../../../ui/anatomy";
// A place filling a box, as Pixel City draws it (design-system 4.5.1: the
// Home hero, the onboarding stage, the peek): the artwork as a covering
// picture, softened as a backdrop.

import { useRef } from "react";
import { useStore } from "zustand";

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { useCatalogBackground } from "../../../ui/art/useCatalogBackground";

export function PlaceScene({ place, scope, part }: { place: PlaceRef; scope: string; part: string }) {
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const root = useRef<HTMLSpanElement>(null);
  useCatalogBackground(root, place.id, dpr, true);
  return (
    <span ref={root} {...anatomyProps("span", {
"data-scope": scope,
"data-part": part,
"data-catalog": "",
"aria-hidden": "true"
})} />
  );
}
