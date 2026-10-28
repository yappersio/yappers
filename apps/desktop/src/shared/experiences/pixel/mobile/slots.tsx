import { useContext, useMemo, useRef, useSyncExternalStore } from "react";
import { useStore } from "zustand";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { MobileVoiceContext } from "../../../../mobile/MobileVoiceBar";
import type { MobileSlotProps } from "../../../theme/mobileKit";
import { useMobileAmbientLoop } from "../../../ui/motion/mobileAmbient";
import { windowSizeStore } from "../../../ui/portal/worldBakeQueue";
import { CLOUD_ROWS } from "../art/sprites";
import { PlaceScene } from "../decor/PlaceScene";
import { useBarBuildings } from "../decor/barBuildings";
import { PixelCanvas, PixelSprite, snappedCell } from "../decor/PixelSprite";
import { barArtGrid } from "../decor/skyline";
import { rooftop } from "../decor/VoiceStageDecor";
import type { PixelLook } from "../palettes";

const SERVER_SIZE = { width: 393, height: 852 };
const CLOUD_COLOURS = {
  "pixel-light": { H: "#fffcf2", C: "#fff5d8", S: "#ead6ad" },
  "pixel-dark": { H: "#3d5a7a", C: "#2b4a6b", S: "#1c3452" },
};
function useCity() {
  const look = useStore(appliedAppearanceStore, state => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, state => state.effective.dpr);
  const size = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, () => SERVER_SIZE);
  return { look: (look === "pixel-dark" ? look : "pixel-light") as PixelLook, dpr, width: size.width || 393 };
}

function Clouds({ look }: { look: PixelLook }) {
  const clouds = useRef<HTMLDivElement>(null);
  useMobileAmbientLoop("decor", clouds, element => [element.animate(
    [{ transform: "translateX(-32px)" }, { transform: "translateX(32px)" }],
    { duration: 120_000, direction: "alternate", iterations: Infinity, easing: "steps(32, jump-end)" })]);
  return <div ref={clouds} className="mobile-pixel-clouds">
    <PixelSprite sprite={{ rows: CLOUD_ROWS.a, palette: CLOUD_COLOURS[look] }} />
    <PixelSprite sprite={{ rows: CLOUD_ROWS.b, palette: CLOUD_COLOURS[look] }} />
    <PixelSprite sprite={{ rows: CLOUD_ROWS.c, palette: CLOUD_COLOURS[look] }} />
  </div>;
}

export function HeaderArt(_props: MobileSlotProps["MobileHeaderArt"]) {
  const owner = useContext(MobileVoiceContext)!;
  // The persistent header keeps the dock and voice-summary sprites assigned even off screen.
  useBarBuildings(owner.accountId, owner.spaces);
  const { look, dpr, width } = useCity();
  const cell = snappedCell(2, dpr);
  const city = useMemo(() => barArtGrid(width, cell, look), [width, cell, look]);
  return <div data-scope="pixel-mobile" data-part="skyline" className="mobile-pixel-skyline">
    <div className="mobile-pixel-sky" /><Clouds look={look} />
    <div className="mobile-pixel-city"><PixelCanvas grid={city} cell={cell} /></div>
  </div>;
}

export function TabBed(_props: MobileSlotProps["MobileTabBed"]) {
  return <span data-scope="pixel-mobile" data-part="dock-bed" className="mobile-pixel-dock-bed" />;
}

export function HomeHero({ place, children }: MobileSlotProps["MobileHomeHero"]) {
  return <section data-scope="pixel-mobile" data-part="hero" className="mobile-pixel-hero">
    <div className="mobile-pixel-hero-art"><PlaceScene place={place} scope="pixel-mobile" part="hero-place" /></div>
    <div className="mobile-pixel-hero-plate">{children}</div>
  </section>;
}

export function VoiceStage(_props: MobileSlotProps["MobileVoiceStage"]) {
  const { look, width, dpr } = useCity();
  const cell = snappedCell(2, dpr);
  const roof = useMemo(() => rooftop(Math.ceil(width / cell), look), [width, cell, look]);
  return <div data-scope="pixel-mobile" data-part="voice-room" className="mobile-pixel-voice-room">
    <div className="mobile-pixel-sky" /><Clouds look={look} />
    <svg className="mobile-pixel-festoon" viewBox="0 0 100 12" preserveAspectRatio="none" shapeRendering="crispEdges">
      <path d="M0 1H12V3H25V5H37V7H63V5H75V3H88V1H100" fill="none" stroke="var(--hub-line-strong)" strokeWidth=".5" />
      {[12,25,37,50,63,75,88].map((x,index) => <rect key={x} x={x} y={index < 3 ? index*2+3 : index > 3 ? (6-index)*2+3 : 7} width="1.5" height="1.5" fill="var(--pixel-cream)" />)}
    </svg>
    <div className="mobile-pixel-rooftop"><PixelCanvas grid={roof} cell={cell} /></div>
  </div>;
}
