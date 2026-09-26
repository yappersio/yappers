// The picture in a beacon's lens (the mockup's `thumbFor`): an artwork cut as
// the mockup crops it (world.ts `artworkLensUrl`), a generated place as the
// pack's lens thumbnail (renderThumb). Null while it is loading.

import { useEffect, useState } from "react";

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
import { artworkLensUrl } from "../world";

/** The lens's CSS edge at its largest (the focused beacon). */
const LENS_PX = 58;

export function useLens(place: PlaceRef): string | null {
  const art = usePlaceArt({ place, kind: "thumb", size: LENS_PX });
  const id = place.kind === "artwork" ? place.id : null;
  const [artwork, setArtwork] = useState<{ id: string; url: string } | null>(null);
  useEffect(() => {
    if (id === null) return undefined;
    let current = true;
    void artworkLensUrl(id).then(
      (url) => {
        if (current) setArtwork({ id, url });
      },
      () => undefined,
    );
    return () => {
      current = false;
    };
  }, [id]);
  if (id !== null) return artwork !== null && artwork.id === id ? artwork.url : null;
  return art.status === "url" ? art.url : null;
}
