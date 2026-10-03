import { anatomyProps } from "../../../ui/anatomy";
// A place filling a box, as Pixel City draws it (design-system 4.5.1: the
// Home hero, the onboarding stage, the peek): an artwork as a covering
// picture, a generated place as its pixel scene with about `columns` cells
// across the box, each cell a whole number of device pixels (the smallest
// integer device scale that covers the box). The box is measured by a
// ResizeObserver, taken at first and then only once a window resize settles.

import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import { useStore } from "zustand";

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { ARTWORK_SOURCE } from "../../../ui/art/artworks";
import { derivePlace } from "../../../ui/art/placeModel";
import { windowSizeStore } from "../../../ui/portal/worldBakeQueue";
import { sceneGrid } from "../art/renderPlace";
import { PixelCanvas } from "./PixelSprite";

const NO_WINDOW = { width: 1440, height: 900 };

interface Box {
  w: number;
  h: number;
}

export function PlaceScene({ place, columns, scope, part }: { place: PlaceRef; columns: number; scope: string; part: string }) {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const settled = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, () => NO_WINDOW);
  const root = useRef<HTMLSpanElement>(null);
  const measured = useRef<Box>({ w: 0, h: 0 });
  const [box, setBox] = useState<Box | null>(null);
  useLayoutEffect(() => {
    const element = root.current;
    if (element === null) return undefined;
    const observer = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      if (rect === undefined) return;
      measured.current = { w: rect.width, h: rect.height };
      setBox((current) => current ?? measured.current);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    if (measured.current.w > 0) setBox(measured.current);
  }, [settled]);
  const scene = useMemo(() => {
    if (place.kind === "artwork" || box === null || box.w <= 0 || box.h <= 0) return null;
    const cell = Math.max(1, Math.ceil((box.w * dpr) / columns)) / dpr;
    return { cell, grid: sceneGrid(derivePlace(place), look, Math.ceil(box.w / cell), Math.ceil(box.h / cell)) };
  }, [box, columns, dpr, look, place]);
  const style =
    place.kind === "artwork" ? ({ backgroundImage: `url("${ARTWORK_SOURCE[place.id]}")` } as CSSProperties) : undefined;
  return (
    <span ref={root} {...anatomyProps("span", {
"data-scope": scope,
"data-part": part,
"data-artwork": place.kind === "artwork" ? "" : undefined,
"aria-hidden": "true",
"style": style
})}>
      {scene !== null && <PixelCanvas grid={scene.grid} cell={scene.cell} scope={scope} part={`${part}-scene`} />}
    </span>
  );
}
