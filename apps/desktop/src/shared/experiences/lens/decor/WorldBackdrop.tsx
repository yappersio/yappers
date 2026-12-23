// Aperture's world (decision, 2026-10-05): the current place, still and full bleed behind the panels,
// as the other looks show theirs; Aperture's own motion stays in its lenses and portals. The two
// world slots a portal swaps stay as the default's (Aperture's portal draws its own layers), over
// the picture. The world bitmap is the shared bake (`usePlaceArt` kind "world"), drawn once per
// place and window size. A new place outside a portal (a page switch: a Space, then People) fades
// in over the one on screen in a second picture, as the other looks' worlds do, so the light
// behind the panels never jumps; reduced motion and a portal draw it at once.

import { useLayoutEffect, useRef } from "react";
import { useStore } from "zustand";

import type { WorldBackdropProps } from "../../../theme/decorSlots";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
import { tokenTime } from "../../../ui/overlay/useHubFloating";
import { portalStore } from "../../../ui/portal/portalStore";
import { textures } from "../../../ui/portal/textureCache";
import { createWorldHandle } from "../../../ui/portal/worldSlots";

function draw(canvas: HTMLCanvasElement, bitmap: ImageBitmap, key: string): void {
  canvas.width = bitmap.width;
  canvas.height = bitmap.height;
  canvas.getContext("2d")?.drawImage(bitmap, 0, 0);
  canvas.dataset.key = key;
}

export function WorldBackdrop({ place, route, handleRef }: WorldBackdropProps) {
  const slotA = useRef<HTMLDivElement>(null);
  const slotB = useRef<HTMLDivElement>(null);
  const pictureA = useRef<HTMLCanvasElement>(null);
  const pictureB = useRef<HTMLCanvasElement>(null);
  // The picture on screen; the other one takes the next place and fades in over it.
  const front = useRef<"a" | "b">("a");
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const world = usePlaceArt({ place, kind: "world" });
  const key = world.status === "bitmap" ? world.key : null;

  useLayoutEffect(() => {
    if (slotA.current === null || slotB.current === null) return undefined;
    handleRef(createWorldHandle([slotA.current, slotB.current]));
    return () => handleRef(null);
  }, [handleRef]);

  useLayoutEffect(() => {
    const shown = (front.current === "a" ? pictureA : pictureB).current;
    const incoming = (front.current === "a" ? pictureB : pictureA).current;
    const bitmap = key === null ? null : textures.get(key);
    if (shown === null || incoming === null || bitmap === null || key === null || shown.dataset.key === key) {
      return undefined;
    }
    const duration = tokenTime(shown, "--hub-motion-utility");
    if (shown.dataset.key === undefined || reduced || duration === 0 || portalStore.getState().phase !== "idle") {
      draw(shown, bitmap, key);
      return undefined;
    }
    draw(incoming, bitmap, key);
    // The picture on screen steps under the incoming one, whichever of the two it is, and stays
    // under everything else in the world (the slots, the shade).
    shown.style.zIndex = "-1";
    const fade = incoming.animate([{ opacity: 0 }, { opacity: 1 }], { duration, easing: "linear", fill: "backwards" });
    let done = false;
    void fade.finished.then(
      () => {
        done = true;
        front.current = front.current === "a" ? "b" : "a";
        // The picture left behind keeps nothing (its bitmap's memory goes with it).
        shown.width = 0;
        shown.height = 0;
        delete shown.dataset.key;
        shown.style.zIndex = "";
      },
      () => undefined,
    );
    return () => {
      if (done) return;
      // Another place came first: it takes the picture on screen, with no half-faded layer left.
      fade.cancel();
      incoming.width = 0;
      incoming.height = 0;
      delete incoming.dataset.key;
      shown.style.zIndex = "";
    };
  }, [key, reduced]);

  return (
    <div data-scope="world" data-part="root" data-route={route} data-decor="" aria-hidden="true"
      className="hub-has-scope hub-scope-world hub-has-part hub-part-root"
    >
      <canvas ref={pictureA} data-scope="world" data-part="picture"
        className="hub-has-scope hub-scope-world hub-has-part hub-part-picture"
      />
      <canvas ref={pictureB} data-scope="world" data-part="picture"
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
