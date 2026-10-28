import { HeaderContent } from "../../../../app/shell/HeaderContent";
// Pixel City's shell layout (design-system 4.5 "Shell", 9.9; the mockup's
// `.bar` and `.stage` at 1440 x 900): the 84 px skyline bar across the top
// -- dithered sky bands, drifting pixel clouds, the far and near cities on
// the fisheye horizon -- carrying the home dome (the wordmark as the Home
// link), the personal dock (the system navigation's plate at x 94), the
// landmarks, the search plate, the status sign on the ground and the
// window controls; below it the 288 px nav column, the warm stage and the
// 272 px context column, 2 px dividers inside the columns. The DOM order of
// 9.2 stays; the skin (styles/skins/shell-pixel.css) places every part. The
// bar is the world: no backdrop sits behind the panels. Clouds drift in 2 px
// steps and the status sign's last bar blinks (ambient loops); the portal
// covers everything under the bar, which stays live.
// HeaderContent keeps brand, flexible middle, search and captions in the owner order.

import { useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties, type RefObject } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { ShellLayoutProps } from "../../../theme/decorSlots";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { windowSizeStore } from "../../../ui/portal/worldBakeQueue";
import { CLOUD_ROWS } from "../art/sprites";
import { isPixelLook } from "../palettes";
import { BLINK_KEYS, NET_BLINK_MS } from "../portal/curves";
import { PixelCanvas, PixelSprite, snappedCell } from "./PixelSprite";
import { BAR_CLOUDS, CLOUD_ENTER_PAST, CLOUD_LEAVE_AT, CLOUD_STEPS, barArtGrid, cloudPose } from "./skyline";

/** The clouds' colours by day (the mockup's CLOUD_PAL) and by night. */
const CLOUD_PALETTE = {
  "pixel-light": { H: "#fffdf0", C: "#fbefcc", S: "#c9ddee" },
  "pixel-dark": { H: "#3d5a7a", C: "#2b4a6b", S: "#1c3452" },
} as const;

const NO_WINDOW = { width: 1440, height: 900 };

/** The status sign's last bar (the pill's dot) blinks; followed across re-renders (the pill is the host's). */
function useStatusBlink(header: RefObject<HTMLElement | null>): void {
  const [dot, setDot] = useState<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const next = header.current?.querySelector<HTMLElement>('[data-scope="status-pill"][data-part="dot"]') ?? null;
    if (next !== dot) setDot(next);
  });
  const ref = useMemo(() => ({ current: dot }), [dot]);
  useAmbientLoop("beacon", ref, (element, mode) => [
    element.animate(BLINK_KEYS, { duration: mode === "slow" ? 10_000 : NET_BLINK_MS, iterations: Infinity }),
  ]);
}

/** The bar's clouds, drifting across `width` in 2 px steps (built again when the width settles). */
function Clouds({ width, palette }: { width: number; palette: (typeof CLOUD_PALETTE)[keyof typeof CLOUD_PALETTE] }) {
  const clouds = useRef<HTMLDivElement>(null);
  useAmbientLoop("decor", clouds, (element) =>
    [...element.children].map((cloud, index) => {
      const spec = BAR_CLOUDS[index];
      return cloud.animate(
        [{ transform: `translateX(${width + CLOUD_ENTER_PAST}px)` }, { transform: `translateX(${CLOUD_LEAVE_AT}px)` }],
        {
          duration: spec.seconds * 1000,
          delay: spec.delaySeconds * 1000,
          iterations: Infinity,
          easing: `steps(${CLOUD_STEPS}, jump-none)`,
        },
      );
    }),
  );
  return (
    <div ref={clouds} data-scope="skyline" data-part="clouds"
      className="hub-has-scope hub-scope-skyline hub-has-part hub-part-clouds"
    >
      {BAR_CLOUDS.map((cloud, index) => (
        <span
          key={index}
          data-scope="skyline"
          data-part="cloud"
          style={
            {
              "--_y": `${cloud.y}px`,
              transform: `translateX(${cloudPose(width + CLOUD_ENTER_PAST, CLOUD_LEAVE_AT, cloud.seconds, cloud.delaySeconds)}px)`,
            } as CSSProperties
          }
          className="hub-has-scope hub-scope-skyline hub-has-part hub-part-cloud"
        >
          <PixelSprite sprite={{ rows: CLOUD_ROWS[cloud.kind], palette }} />
        </span>
      ))}
    </div>
  );
}

/** The bar's art: sky dither rows, clouds and the cities on their ground. */
export function SkylineArt() {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const size = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, () => NO_WINDOW);
  const pixelLook = isPixelLook(look) ? look : "pixel-light";
  const cell = snappedCell(2, dpr);
  const city = useMemo(() => barArtGrid(size.width, cell, pixelLook), [size.width, cell, pixelLook]);
  return (
    <div data-scope="skyline" data-part="art" aria-hidden="true"
      className="hub-has-scope hub-scope-skyline hub-has-part hub-part-art"
    >
      <i data-scope="skyline" data-part="dither" data-band="1"
        className="hub-has-scope hub-scope-skyline hub-has-part hub-part-dither"
      />
      <i data-scope="skyline" data-part="dither" data-band="2"
        className="hub-has-scope hub-scope-skyline hub-has-part hub-part-dither"
      />
      <i data-scope="skyline" data-part="dither" data-band="3"
        className="hub-has-scope hub-scope-skyline hub-has-part hub-part-dither"
      />
      <i data-scope="skyline" data-part="dither" data-band="4"
        className="hub-has-scope hub-scope-skyline hub-has-part hub-part-dither"
      />
      <Clouds key={size.width} width={size.width} palette={CLOUD_PALETTE[pixelLook]} />
      <PixelCanvas grid={city} cell={cell} scope="skyline" part="city" />
    </div>
  );
}

export function ShellLayout({
  home,
  sysnav,
  switcher,
  search,
  status,
  windowControls,
  nav,
  stage,
  context,
  world,
  bannerLabel,
}: ShellLayoutProps) {
  const header = useRef<HTMLElement>(null);
  useStatusBlink(header);
  return (
    <div data-scope="shell" data-part="layout" data-layout="pixel"
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-layout"
    >
      {world}
      <header ref={header} data-scope="shell" data-part="titlebar" data-region="banner" data-hub-chrome="" aria-label={bannerLabel}
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar"
      >
        <div data-scope="shell" data-part="titlebar-drag" data-tauri-drag-region="" aria-hidden="true"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar-drag"
        />
        <SkylineArt />
        <HeaderContent brand={home} switcher={switcher} sysnav={sysnav} status={status}
          search={search} windowControls={windowControls} />
      </header>
      {nav}
      {stage}
      {context}
    </div>
  );
}
