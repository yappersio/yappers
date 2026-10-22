import { useI18n } from "../../../i18n/I18nProvider";
import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import type { LookId } from "../../theme/experiences";
import { HubChoiceCards } from "../primitive/HubChoiceCards";
import { backdropChoices,catalogLabel } from "./catalogChoices";
import { usePlaceArt } from "./usePlaceArt";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import { MobileBackdropPicker } from "../../../mobile/MobileBackdropPicker";
/** `seed` generates the four scene choices; `null` offers the catalog alone. */
export interface BackdropPickerProps {seed:string|null;look:LookId;legend:string;value:string;onValueIntent(value:string):void;onValueChange(value:string):void}
export function BackdropPicker(props: BackdropPickerProps) {
  return isMobileRuntime() ? <MobileBackdropPicker {...props} /> : <DesktopBackdropPicker {...props} />;
}
function DesktopBackdropPicker({seed,look,legend,value,onValueIntent,onValueChange}:BackdropPickerProps) {
  const {messages}=useI18n();const copy=messages.backdrops;
  return <HubChoiceCards legend={legend} value={value} onValueIntent={onValueIntent} onValueChange={onValueChange} options={backdropChoices(seed,look).map((choice)=>({value:choice.key,group:copy.groups[choice.group],label:choice.image===undefined?copy.scene(choice.number??1):catalogLabel(choice.image,copy),preview:<BackdropThumb place={choice.place}/>}))}/>;
}
export function BackdropThumb({place}:{place:PlaceRef}) {
  const art=usePlaceArt({place,kind:"thumb",size:120});
  return <span data-scope="space-backdrop" data-part="thumb" aria-hidden="true" className="hub-has-scope hub-scope-space-backdrop hub-has-part hub-part-thumb">{art.status==="url"&&<img src={art.url} loading="lazy" decoding="async" alt="" draggable={false}/>}</span>;
}
