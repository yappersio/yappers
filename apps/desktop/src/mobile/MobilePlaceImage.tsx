import { useRef } from "react";
import type { PlaceRef } from "../state/appearance/spaceArtStore";
import { useCatalogBackground } from "../shared/ui/art/useCatalogBackground";

/** A sharp catalog crop at the phone's display density, independent of baked glass textures. */
export function MobilePlaceImage({ place, className }: { place: PlaceRef; className?: string }) {
  const image = useRef<HTMLImageElement>(null);
  useCatalogBackground(image, place.id, Math.min(3, globalThis.devicePixelRatio || 1));
  return <img ref={image} className={className} alt="" draggable={false} decoding="async"
    data-mobile-place-image="" onLoad={event => { event.currentTarget.dataset.artReady = ""; }} />;
}
