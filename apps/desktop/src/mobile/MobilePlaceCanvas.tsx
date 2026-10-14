import { useLayoutEffect, useRef } from "react";
import type { PlaceRef } from "../state/appearance/spaceArtStore";
import { usePlaceArt } from "../shared/ui/art/usePlaceArt";
import { textures } from "../shared/ui/portal/textureCache";

/** The desktop's cached world or blurred copy. The pack owns its reading grade; no live blur. */
export function MobilePlaceCanvas({ place, glass = false, className }: {
  place: PlaceRef; glass?: boolean; className?: string;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const art = usePlaceArt({ place, kind: glass ? "glass" : "world", size: 0 });
  const key = art.status === "bitmap" ? art.key : null;
  useLayoutEffect(() => {
    const element = canvas.current, bitmap = key === null ? null : textures.get(key);
    if (!element) return;
    if (!bitmap) { element.width=1; element.height=1; return; }
    element.width = bitmap.width; element.height = bitmap.height;
    element.getContext("2d")?.drawImage(bitmap, 0, 0);
  }, [key]);
  return <canvas ref={canvas} className={className} data-ready={key === null ? undefined : ""} aria-hidden="true" />;
}
