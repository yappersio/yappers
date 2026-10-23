import { startTransition, useEffect, useState } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import type { LookId } from "../../theme/experiences";
import { HubChoiceCards } from "../primitive/HubChoiceCards";
import { backdropGroups,catalogLabel,type BackdropSection } from "./catalogChoices";
import { catalogThumbnail } from "./catalogImages";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import { MobileBackdropPicker } from "../../../mobile/MobileBackdropPicker";
/** The backdrop gallery: every catalog image in every look, in sections (`backdropGroups`). */
export interface BackdropPickerProps {look:LookId;legend:string;value:string;onValueIntent(value:string):void;onValueChange(value:string):void}
export function BackdropPicker(props: BackdropPickerProps) {
  return isMobileRuntime() ? <MobileBackdropPicker {...props} /> : <DesktopBackdropPicker {...props} />;
}
/** A section's title: the gallery's own, or the set's experience name (which stays English, D4). */
export function useSectionTitle():(section:BackdropSection)=>string {
  const {messages}=useI18n();
  return (section)=>section==="look"||section==="shared"?messages.backdrops.sections[section]:messages.appearance.experiences[section].name;
}
/** Every catalog image as a card. The cards render in a transition after the page's first commit,
 * so opening Appearance never waits on (or blocks a frame for) the whole gallery. */
function DesktopBackdropPicker({look,legend,value,onValueIntent,onValueChange}:BackdropPickerProps) {
  const {messages}=useI18n();const title=useSectionTitle();
  const [shown,setShown]=useState(false);
  useEffect(()=>{startTransition(()=>setShown(true));},[]);
  return <HubChoiceCards legend={legend} value={value} onValueIntent={onValueIntent} onValueChange={onValueChange} options={!shown?[]:backdropGroups(look).flatMap((group)=>group.choices.map((choice)=>({value:choice.key,group:title(group.section),label:catalogLabel(choice.image,messages.backdrops),preview:<BackdropThumb place={choice.place}/>})))}/>;
}
/** A picker card's picture: the 320 px thumbnail, loaded lazily, never softened. */
export function BackdropThumb({place}:{place:PlaceRef}) {
  return <span data-scope="space-backdrop" data-part="thumb" aria-hidden="true" className="hub-has-scope hub-scope-space-backdrop hub-has-part hub-part-thumb"><img src={catalogThumbnail(place.id)} loading="lazy" decoding="async" alt="" draggable={false}/></span>;
}
