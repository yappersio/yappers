import { useI18n } from "../../../i18n/I18nProvider";
import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import type { LookId } from "../../theme/experiences";
import { HubChoiceCards } from "../primitive/HubChoiceCards";
import { backdropChoices,catalogLabel } from "./catalogChoices";
import { usePlaceArt } from "./usePlaceArt";
export function BackdropPicker({seed,look,legend,value,onValueIntent,onValueChange}:{seed:string;look:LookId;legend:string;value:string;onValueIntent(value:string):void;onValueChange(value:string):void}) {
  const {messages}=useI18n();const copy=messages.backdrops;
  return <HubChoiceCards legend={legend} value={value} onValueIntent={onValueIntent} onValueChange={onValueChange} options={backdropChoices(seed,look).map((choice)=>({value:choice.key,group:copy.groups[choice.group],label:choice.image===undefined?copy.scene(choice.number??1):catalogLabel(choice.image,copy),preview:<BackdropThumb place={choice.place}/>}))}/>;
}
function BackdropThumb({place}:{place:PlaceRef}) {
  const art=usePlaceArt({place,kind:"thumb",size:120});
  return <span data-scope="space-backdrop" data-part="thumb" aria-hidden="true" className="hub-has-scope hub-scope-space-backdrop hub-has-part hub-part-thumb">{art.status==="url"&&<img src={art.url} loading="lazy" decoding="async" alt="" draggable={false}/>}</span>;
}
