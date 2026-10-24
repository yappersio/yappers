import { useRef } from "react";
import type { MobileSlotProps } from "../../../theme/mobileKit";
import { MobilePlaceCanvas } from "../../../../mobile/MobilePlaceCanvas";
import { useMobileAmbientLoop } from "../../../ui/motion/mobileAmbient";
import { placeKey } from "../../../ui/art/placeModel";
import { DoorArt } from "../decor/SpaceSwitcher";
import { Barcode } from "../decor/Texture";

function Sweep() {
  const sweep = useRef<HTMLSpanElement>(null);
  useMobileAmbientLoop("drift", sweep, element => [element.animate(
    [{ transform:"translateY(-180px)", opacity:0 }, { transform:"translateY(0)", opacity:.8, offset:.15 },
      { transform:"translateY(180px)", opacity:0, offset:.75 }, { transform:"translateY(180px)", opacity:0 }],
    { duration:7_000, iterations:Infinity, easing:"linear" })]);
  return <span ref={sweep} className="mobile-relay-sweep" />;
}

export function HeaderArt(_props: MobileSlotProps["MobileHeaderArt"]) {
  const signal=useRef<HTMLElement>(null);
  useMobileAmbientLoop("decor",signal,element=>[element.animate([{opacity:.4},{opacity:1}],
    {duration:4_800,direction:"alternate",iterations:Infinity,easing:"ease-in-out"})]);
  return <div data-scope="relay-mobile" data-part="header" className="mobile-relay-header"><i /><i ref={signal}/></div>;
}

export function DockItem({ item, current, index }: MobileSlotProps["MobileDockItem"]) {
  return <span data-scope="relay-mobile" data-part="door" className="mobile-relay-poster" data-current={current?"":undefined}
    data-compact={index===undefined?"":undefined} aria-hidden="true">
    <span className="mobile-relay-poster-head"><b data-user-text="">{item.code}</b>{index!==undefined&&<small>{String(index+1).padStart(2,"0")}</small>}</span>
    <span className="mobile-relay-poster-art"><DoorArt item={item} still /></span>
    <span className="mobile-relay-poster-name" data-user-text="" dir="auto">{item.name}</span><i className="mobile-relay-hazard" />
  </span>;
}

export function HomeHero({ place, children }: MobileSlotProps["MobileHomeHero"]) {
  return <section data-scope="relay-mobile" data-part="hero" className="mobile-relay-hero">
    <div className="mobile-relay-hero-art"><MobilePlaceCanvas place={place} /><Sweep />
      <span className="mobile-relay-hero-barcode"><Barcode seed={placeKey(place)} width={72} height={18} /></span></div>
    <div className="mobile-relay-hero-identity">{children}</div><i className="mobile-relay-hazard" />
  </section>;
}

export function VoiceStage(_props: MobileSlotProps["MobileVoiceStage"]) {
  return <div data-scope="relay-mobile" data-part="voice-stage" className="mobile-relay-voice-stage"><Sweep /></div>;
}

export function TabBed(_props: MobileSlotProps["MobileTabBed"]) {
  return <span data-scope="relay-mobile" data-part="hazard" className="mobile-relay-hazard" />;
}
