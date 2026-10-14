import { useRef, type CSSProperties } from "react";
import type { MobileSlotProps } from "../../../theme/mobileKit";
import { MobilePlaceCanvas } from "../../../../mobile/MobilePlaceCanvas";
import { useMobileAmbientLoop } from "../../../ui/motion/mobileAmbient";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
import { useSpaceIconUrl } from "../../../../features/scopedSpaces/spaceImages";
import { lineColor } from "../palettes";

function Beacon({ className = "" }: { className?: string }) {
  const beacon=useRef<HTMLSpanElement>(null);
  useMobileAmbientLoop("beacon",beacon,element=>[element.animate([{opacity:.3},{opacity:1}],
    {duration:3_200,direction:"alternate",iterations:Infinity,easing:"ease-in-out"})]);
  return <span ref={beacon} className={`mobile-night-beacon ${className}`} />;
}

export function HeaderArt(_props: MobileSlotProps["MobileHeaderArt"]) {
  return <div data-scope="night-mobile" data-part="header" className="mobile-night-header-line">
    <i /><i /><i /><Beacon /></div>;
}

export function TabBed(_props: MobileSlotProps["MobileTabBed"]) {
  return <span data-scope="night-mobile" data-part="transit-line" className="mobile-night-tab-line" />;
}

export function TabMarker(_props: MobileSlotProps["MobileTabMarker"]) {
  return <span className="mobile-night-tab-station" />;
}

export function DockItem({ item, current }: MobileSlotProps["MobileDockItem"]) {
  const icon=useSpaceIconUrl(item.spaceId),art=usePlaceArt({place:item.place,kind:"thumb",size:48});
  const url=icon??(art.status==="url"?art.url:null);
  return <span data-scope="night-mobile" data-part="station" data-current={current?"":undefined} className="mobile-night-station"
    style={{"--mobile-night-line":lineColor(item.spaceId,item.place)} as CSSProperties} aria-hidden="true">
    <span className="mobile-night-station-window">{url?<img src={url} alt="" draggable={false}/>:<b>{item.code}</b>}</span>
  </span>;
}

export function HomeHero({ place, children }: MobileSlotProps["MobileHomeHero"]) {
  return <section data-scope="night-mobile" data-part="hero" className="mobile-night-hero">
    <div className="mobile-night-hero-art"><MobilePlaceCanvas place={place}/><Beacon className="mobile-night-hero-light"/></div>
    <div className="mobile-night-platform-sign">{children}</div>
  </section>;
}

export function Backdrop({ place }: MobileSlotProps["MobileBackdrop"]) {
  return <div data-scope="night-mobile" data-part="backdrop" className="mobile-night-backdrop">
    <MobilePlaceCanvas place={place} glass />
  </div>;
}

export function VoiceStage({ place }: MobileSlotProps["MobileVoiceStage"]) {
  return <div data-scope="night-mobile" data-part="voice-stage" className="mobile-night-voice-stage">
    <MobilePlaceCanvas place={place}/><div className="mobile-night-voice-veil"/>
  </div>;
}
