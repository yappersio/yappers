import { useRef } from "react";
import type { MobileSlotProps } from "../../../theme/mobileKit";
import { MobilePlaceCanvas } from "../../../../mobile/MobilePlaceCanvas";
import { useMobileAmbientLoop } from "../../../ui/motion/mobileAmbient";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
import { useSpaceIconUrl } from "../../../../features/scopedSpaces/spaceImages";
import { PlaceView } from "../decor/SpaceSwitcher";

function World({ place, soft = false }: { place: MobileSlotProps["MobileBackdrop"]["place"]; soft?: boolean }) {
  return <div className="mobile-sky-world"><MobilePlaceCanvas place={place}/>
    {soft && <MobilePlaceCanvas place={place} glass className="mobile-sky-soft"/>}
    <span className="mobile-sky-light"/></div>;
}

/** One compositor layer for the flock and soft cloud shadow; no per-frame canvas drawing. */
function Weather() {
  const layer = useRef<HTMLDivElement>(null);
  useMobileAmbientLoop("decor", layer, element => [element.animate(
    [{ transform: "translateX(-12px)", opacity: .35 }, { transform: "translateX(36px)", opacity: .7 }],
    { duration: 24_000, direction: "alternate", iterations: Infinity, easing: "ease-in-out" },
  )]);
  return <div ref={layer} className="mobile-sky-weather"><span/>
    <svg viewBox="0 0 64 24" aria-hidden="true"><path d="M4 12q5-6 10 0q5-6 10 0M26 4q4-5 8 0q4-5 8 0M40 18q3.5-4 7 0q3.5-4 7 0"/></svg>
  </div>;
}

export function HeaderArt({ place }: MobileSlotProps["MobileHeaderArt"]) {
  return <div data-scope="sky-mobile" data-part="header" className="mobile-sky-header-art"><MobilePlaceCanvas place={place}/></div>;
}
export function TabMarker(_props: MobileSlotProps["MobileTabMarker"]) {
  return <span className="mobile-sky-tab-pip"/>;
}
export function DockItem({ item, current }: MobileSlotProps["MobileDockItem"]) {
  const icon = useSpaceIconUrl(item.spaceId), art = usePlaceArt({ place: item.place, kind: "porthole", size: 48 });
  const url = icon ?? (art.status === "url" ? art.url : null);
  return <span data-scope="sky-mobile" data-part="window" data-current={current ? "" : undefined} className="mobile-sky-window" aria-hidden="true">
    {url ? <img src={url} alt="" draggable={false}/> : <b>{item.code}</b>}
  </span>;
}
export function HomeHero({ place, children }: MobileSlotProps["MobileHomeHero"]) {
  return <section data-scope="sky-mobile" data-part="hero" className="mobile-sky-hero">
    <div className="mobile-sky-hero-window"><PlaceView place={place} w={360} h={176} framing="peek"/><Weather/></div>
    <div className="mobile-sky-greeting">{children}</div>
  </section>;
}
export function Backdrop({ place }: MobileSlotProps["MobileBackdrop"]) {
  const layer = useRef<HTMLDivElement>(null);
  useMobileAmbientLoop("drift", layer, element => [element.animate(
    [{ transform: "scale(1)" }, { transform: "scale(1.04)" }],
    { duration: 120_000, direction: "alternate", iterations: Infinity, easing: "ease-in-out" },
  )]);
  return <div ref={layer} data-scope="sky-mobile" data-part="backdrop" className="mobile-sky-backdrop"><World place={place} soft/></div>;
}
export function VoiceStage({ place }: MobileSlotProps["MobileVoiceStage"]) {
  return <div data-scope="sky-mobile" data-part="voice-stage" className="mobile-sky-voice-stage"><World place={place} soft/><Weather/>
    <span className="mobile-sky-haze"/></div>;
}
export function ProfileBanner({ place }: MobileSlotProps["MobileProfileBanner"]) {
  return <div className="mobile-sky-profile-banner"><World place={place}/></div>;
}
