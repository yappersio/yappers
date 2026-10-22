import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import type { LookId } from "../../theme/experiences";
import { catalogForLook,type CatalogImage } from "./catalogModel";
export interface BackdropCopy {
  groups:Record<"scenes"|"cities"|"abstract"|"generative"|"regions",string>;
  names:Record<string,string>;
  scene(number:number):string;abstract(number:number):string;generative(number:number):string;
}
export function catalogLabel(image:CatalogImage,copy:BackdropCopy):string {
  if(image.group==="abstract")return copy.abstract(image.ordinal??0);
  if(image.group==="generative")return copy.generative(image.ordinal??0);
  return copy.names[image.name??""]??image.id;
}
/** The picker's choices: four scenes generated from `seed` (none for `null`), then the look's catalog. */
export function backdropChoices(seed:string|null,look:LookId):readonly {key:string;place:PlaceRef;group:"scenes"|CatalogImage["group"];image?:CatalogImage;number?:number}[] {
  return [...(seed===null?[]:([0,1,2,3] as const).map((variant)=>({key:`scene-${variant}`,place:{kind:"generated",seed,variant} as const,group:"scenes" as const,number:variant+1}))),
    ...catalogForLook(look).map((image)=>({key:image.id,place:{kind:"catalog",id:image.id} as const,group:image.group,image}))];
}
