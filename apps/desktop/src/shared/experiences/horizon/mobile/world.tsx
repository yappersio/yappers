// Horizon's world on the phone: the same baked world the desktop shell shows (world.ts), for the
// phone's window, painted still. The backdrop shows it whole behind Home and the Spaces list
// through a `bitmaprenderer` canvas (a clone of the cached bitmap, no copy), the Home hero crops a
// band of it once per width. Nothing here moves or blurs live.

import { useEffect, useLayoutEffect, useRef } from "react";

import type { MobileSlotProps } from "../../../theme/mobileKit";
import { textures } from "../../../ui/portal/textureCache";
import { followArtworkBox } from "../../../ui/portal/surfaceVisibility";
import { WORLD_BLEED } from "../geometry";
import { clearWorldCanvas, paintWorld } from "../world";
import { useHorizonWorld } from "../decor/useWorld";

/** The place's world behind a screen, framed as the desktop frames it, under a reading veil. */
export function Backdrop({ place }: MobileSlotProps["MobileBackdrop"]) {
  const world = useHorizonWorld(place);
  const canvas = useRef<HTMLCanvasElement>(null);
  const box = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const node = box.current;
    const picture = canvas.current;
    if (!node || !picture) return;
    return followArtworkBox(node, () => {
      const top = `${-Math.round(node.getBoundingClientRect().top) - WORLD_BLEED.top}px`;
      if (picture.style.top !== top) picture.style.top = top;
    });
  }, []);
  useEffect(() => {
    const element = canvas.current;
    if (element === null || world.key === null) return undefined;
    void paintWorld(element, world.key, textures);
    return undefined;
  }, [world.key]);
  useEffect(() => {
    const element = canvas.current;
    return () => { if (element !== null) clearWorldCanvas(element); };
  }, []);
  return (
    <div ref={box} data-scope="horizon-mobile" data-part="backdrop" className="mobile-horizon-backdrop">
      <canvas ref={canvas} className="mobile-horizon-world" data-ready={world.key === null ? undefined : ""}
        style={{
          width: world.width,
          height: world.height + WORLD_BLEED.top + WORLD_BLEED.bottom,
        }} />
      <div className="mobile-horizon-veil" />
    </div>
  );
}

/** The hero band's height, and where it starts in the phone's world (CSS px below the window's top):
 * low enough that an artwork's city, not only its sky, fills the band. */
const BAND_H = 148;
const BAND_FROM = 290;

/** A band of the world, cropped once per width, over the greeting. */
export function HeroBand({ place }: { place: MobileSlotProps["MobileHomeHero"]["place"] }) {
  const world = useHorizonWorld(place);
  const canvas = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    const element = canvas.current;
    const key = world.key;
    if (!element || !key || world.width <= 0) return;
    // The fixed CSS box controls both dimensions independently of the backing store.
    const draw = () => {
      const width = element.clientWidth;
      const bitmap = textures.get(key);
      if (!bitmap || width <= 0) return;
      const scale = bitmap.width / world.width;
      const pixels = Math.round(width * world.dpr);
      const height = Math.round(BAND_H * world.dpr);
      if (element.width !== pixels) element.width = pixels;
      if (element.height !== height) element.height = height;
      const ctx = element.getContext("2d");
      if (!ctx) return;
      const sx = (world.width / 2 - width / 2) * scale;
      const sy = (BAND_FROM + WORLD_BLEED.top) * scale;
      ctx.drawImage(bitmap, sx, sy, width * scale, BAND_H * scale, 0, 0, pixels, height);
    };
    return followArtworkBox(element, draw);
  }, [world.dpr, world.key, world.width]);
  return <canvas ref={canvas} className="mobile-horizon-hero-world" data-ready={world.key === null ? undefined : ""} />;
}
