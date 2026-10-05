// Aperture's world (owner, 2026-10-05): the current place, still and full bleed behind the panels,
// as the other looks show theirs; Aperture's own motion stays in its lenses and portals. The two
// world slots a portal swaps stay as the default's (Aperture's portal draws its own layers), over
// the picture. The world bitmap is the shared bake (`usePlaceArt` kind "world"), drawn once per
// place and window size.

import { useLayoutEffect, useRef } from "react";

import type { WorldBackdropProps } from "../../../theme/decorSlots";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
import { textures } from "../../../ui/portal/textureCache";
import { createWorldHandle } from "../../../ui/portal/worldSlots";

export function WorldBackdrop({ place, route, handleRef }: WorldBackdropProps) {
  const slotA = useRef<HTMLDivElement>(null);
  const slotB = useRef<HTMLDivElement>(null);
  const picture = useRef<HTMLCanvasElement>(null);
  const world = usePlaceArt({ place, kind: "world", size: 0 });
  const key = world.status === "bitmap" ? world.key : null;

  useLayoutEffect(() => {
    if (slotA.current === null || slotB.current === null) return undefined;
    handleRef(createWorldHandle([slotA.current, slotB.current]));
    return () => handleRef(null);
  }, [handleRef]);

  useLayoutEffect(() => {
    const canvas = picture.current;
    const bitmap = key === null ? null : textures.get(key);
    if (canvas === null || bitmap === null) return;
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    canvas.getContext("2d")?.drawImage(bitmap, 0, 0);
  }, [key]);

  return (
    <div data-scope="world" data-part="root" data-route={route} data-decor="" aria-hidden="true"
      className="hub-has-scope hub-scope-world hub-has-part hub-part-root"
    >
      <canvas ref={picture} data-scope="world" data-part="picture"
        className="hub-has-scope hub-scope-world hub-has-part hub-part-picture"
      />
      <div ref={slotA} data-scope="world" data-part="slot"
        className="hub-has-scope hub-scope-world hub-has-part hub-part-slot"
      />
      <div ref={slotB} data-scope="world" data-part="slot"
        className="hub-has-scope hub-scope-world hub-has-part hub-part-slot"
      />
    </div>
  );
}
