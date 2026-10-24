import { useRef } from "react";
import { useSpaceIconUrl } from "../../../../features/scopedSpaces/spaceImages";
import type { MobileSlotProps } from "../../../theme/mobileKit";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
import { useMobileAmbientLoop } from "../../../ui/motion/mobileAmbient";
import { VoiceStageDecor } from "../decor/VoiceStageDecor";
import { MobilePlaceCanvas } from "../../../../mobile/MobilePlaceCanvas";
import { irisPaths } from "../portal/iris";

const HERO_IRIS = irisPaths(.3);

export function HeaderArt({ place, surface }: MobileSlotProps["MobileHeaderArt"]) {
  return surface === "system" ? null : <div data-scope="lens-mobile" data-part="header-art" className="mobile-lens-header" data-surface={surface}>
    <MobilePlaceCanvas place={place} className="mobile-lens-header-picture" />
    <span className="mobile-lens-header-scale" />
  </div>;
}

export function DockItem({ item, current }: MobileSlotProps["MobileDockItem"]) {
  const icon = useSpaceIconUrl(item.spaceId);
  const picture = usePlaceArt({ place: item.place, kind: "thumb" });
  const url = icon ?? (picture.status === "url" ? picture.url : null);
  return <span data-scope="lens-mobile" data-part="dock-lens" data-current={current ? "" : undefined}
    className="mobile-lens-dock" aria-hidden="true"><span className="mobile-lens-dock-glass">
      {url ? <img src={url} alt="" draggable={false} /> : <span data-user-text="">{item.code}</span>}
    </span><i className="mobile-lens-index" /></span>;
}

export function TabMarker(_props: MobileSlotProps["MobileTabMarker"]) {
  return <span data-scope="lens-mobile" data-part="tab-index" className="mobile-lens-tab-index" />;
}

export function HomeHero({ place, children }: MobileSlotProps["MobileHomeHero"]) {
  return <section data-scope="lens-mobile" data-part="hero" className="mobile-lens-hero">
    <div className="mobile-lens-hero-art" aria-hidden="true"><MobilePlaceCanvas place={place} /></div>
    <span className="mobile-lens-hero-dial" aria-hidden="true"><svg viewBox="-500 -500 1000 1000" focusable="false">
      <circle r="480" fill="var(--lens-graphite)" /><path d={HERO_IRIS.blades} fill="var(--hub-text-secondary)" />
      <path d={HERO_IRIS.alt} fill="var(--lens-graphite)" /><path d={HERO_IRIS.edge} fill="none" stroke="var(--lens-mark-glyph)" strokeWidth="8" />
    </svg></span>
    <div className="mobile-lens-hero-content">{children}</div>
  </section>;
}

export function Backdrop({ place }: MobileSlotProps["MobileBackdrop"]) {
  return <div data-scope="lens-mobile" data-part="backdrop" className="mobile-lens-backdrop">
    <MobilePlaceCanvas place={place} />
    <MobilePlaceCanvas place={place} glass className="mobile-lens-reading-glass" />
  </div>;
}

export function TabBed(_props: MobileSlotProps["MobileTabBed"]) {
  const dial = useRef<HTMLSpanElement>(null);
  useMobileAmbientLoop("drift", dial, element => [element.animate(
    [{ transform: "translateX(-4px)" }, { transform: "translateX(4px)" }],
    { duration: 44_000, direction: "alternate", iterations: Infinity, easing: "linear" })]);
  return <span ref={dial} className="mobile-lens-navigation-dial" aria-hidden="true" />;
}

export function VoiceStage({ place, participants }: MobileSlotProps["MobileVoiceStage"]) {
  return <div data-scope="lens-mobile" data-part="voice-stage" className="mobile-lens-voice-stage">
    <VoiceStageDecor place={place} participantsCount={participants} />
  </div>;
}
