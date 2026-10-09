// Horizon's world on the phone: the same baked world the desktop shell shows (world.ts), for the
// phone's window, painted still. The backdrop shows it whole behind Home and the Spaces list
// through a `bitmaprenderer` canvas (a clone of the cached bitmap, no copy), the Home hero crops a
// band of it once per width. Nothing here moves or blurs live.

import { useEffect, useLayoutEffect, useRef, useState } from "react";

import type { MobileSlotProps } from "../../../theme/mobileKit";
import { textures } from "../../../ui/portal/textureCache";
import { WORLD_BLEED } from "../geometry";
import { clearWorldCanvas, paintWorld } from "../world";
import { useHorizonWorld } from "../decor/useWorld";

/** Where the backdrop's box starts in the window (CSS px), measured once per window size. */
function useWindowTop(width: number, height: number) {
  const box = useRef<HTMLDivElement>(null);
  const [top, setTop] = useState(0);
  useLayoutEffect(() => {
    const element = box.current;
    if (element !== null) setTop(Math.round(element.getBoundingClientRect().top));
  }, [width, height]);
  return { box, top };
}

/** The place's world behind a screen, framed as the desktop frames it, under a reading veil. */
export function Backdrop({ place }: MobileSlotProps["MobileBackdrop"]) {
  const world = useHorizonWorld(place);
  const canvas = useRef<HTMLCanvasElement>(null);
  const { box, top } = useWindowTop(world.width, world.height);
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
          top: -top - WORLD_BLEED.top,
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
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const element = canvas.current;
    if (element !== null) setWidth(Math.round(element.getBoundingClientRect().width));
  }, [world.width]);
  useEffect(() => {
    const element = canvas.current;
    const bitmap = world.key === null ? null : textures.get(world.key);
    if (element === null || bitmap === null || width === 0) return;
    const scale = bitmap.width / world.width;
    element.width = Math.round(width * world.dpr);
    element.height = Math.round(BAND_H * world.dpr);
    const ctx = element.getContext("2d");
    if (ctx === null) return;
    const sx = (world.width / 2 - width / 2) * scale;
    const sy = (BAND_FROM + WORLD_BLEED.top) * scale;
    ctx.drawImage(bitmap, sx, sy, width * scale, BAND_H * scale, 0, 0, element.width, element.height);
  }, [width, world.dpr, world.key, world.width]);
  return <canvas ref={canvas} className="mobile-horizon-hero-world" data-ready={world.key === null ? undefined : ""} />;
}
