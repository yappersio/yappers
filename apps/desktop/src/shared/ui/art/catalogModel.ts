// Device-local catalog identity. No URL import or source decode occurs in this model.
import { LOOKS, type ExperienceId, type LookId } from "../../theme/experiences";
import { fnv1a32 } from "./seed";

export const CATALOG_REVISION = "dd674dcf4b90";
export const CATALOG_SIZE = { w:2944,h:1648 } as const;
export const CITY_IDS = ["cologne", "copenhagen", "istanbul", "london", "miami", "new-york", "paris", "rio-de-janeiro", "rome", "sydney", "vienna"] as const;
export const REGION_IDS = ["america", "anatolia", "antarctica", "australia", "europe"] as const;
export const CATALOG_IDS = ["city-cologne", "city-copenhagen", "city-istanbul", "city-london", "city-miami", "city-new-york", "city-paris", "city-rio-de-janeiro", "city-rome", "city-sydney", "city-vienna", "abstract-01", "abstract-02", "abstract-03", "abstract-04", "abstract-05", "abstract-06", "abstract-07", "abstract-08", "abstract-09", "abstract-10", "abstract-11", "abstract-12", "abstract-13", "abstract-14", "abstract-15", "abstract-16", "abstract-17", "region-america", "region-anatolia", "region-antarctica", "region-australia", "region-europe", "generative-01", "generative-02", "generative-03", "generative-04", "generative-05", "generative-06", "generative-07", "generative-08", "generative-09", "generative-10", "generative-11", "generative-12", "generative-13", "generative-14", "generative-15", "generative-16", "generative-17", "generative-18", "generative-19", "generative-20"] as const;
export type CatalogImageId = (typeof CATALOG_IDS)[number];
export type CatalogGroup = "cities" | "regions" | "abstract" | "generative";
export interface CatalogImage { id:CatalogImageId;group:CatalogGroup;asset:string;thumbnail:string;ordinal?:number;name?:string;scheme?:"light"|"dark" }
const known:ReadonlySet<string> = new Set(CATALOG_IDS);
const canonical=new Map<LookId,readonly CatalogImage[]>();
const counts:Record<ExperienceId,number> = {sky:7,night:11,lens:13,horizon:13,pixel:12,relay:17};
export function isCatalogImageId(input:unknown):input is CatalogImageId {
  return typeof input === "string" && /^[a-z0-9-]{1,40}$/.test(input) && known.has(input);
}
function image(id:string,group:CatalogGroup,family:string,stem:string,extra:Partial<CatalogImage>={}):CatalogImage {
  if(!isCatalogImageId(id))throw new Error("Invalid built-in catalog key");
  return {id,group,asset:`${family}/${stem}.avif`,thumbnail:`thumbs/${family}/${stem}.avif`,...extra};
}
/** Canonical order selects stable defaults. Scheme changes only reorder the Generative picker group. */
export function catalogForLook(look:LookId,schemeOrder=true):readonly CatalogImage[] {
  const {experience,scheme}=LOOKS[look];
  const existing=canonical.get(look);if(existing!==undefined){if(!schemeOrder)return existing;return [...existing.filter((image)=>image.group!=="generative"),...existing.filter((image)=>image.group==="generative").sort((a,b)=>Number(b.scheme===scheme)-Number(a.scheme===scheme)||(a.ordinal??0)-(b.ordinal??0))];}
  const cityFamily=experience==="lens"||experience==="horizon"?"sky":experience;
  const cities=CITY_IDS.map((name)=>image(`city-${name}`,"cities",cityFamily,name,{name}));
  const abstract=Array.from({length:counts[experience]},(_,i)=>image(`abstract-${String(i+1).padStart(2,"0")}`,"abstract",experience,`abstract-${String(i+1).padStart(2,"0")}`,{ordinal:i+1}));
  const regions=experience!=="horizon"?[]:REGION_IDS.map((name)=>image(`region-${name}`,"regions","horizon",`region-${name}`,{name}));
  const generative=Array.from({length:20},(_,i)=>image(`generative-${String(i+1).padStart(2,"0")}`,"generative","shared",`generative-${String(i+1).padStart(2,"0")}`,{ordinal:i+1,scheme:i<12?"dark":"light"}));
  canonical.set(look,Object.freeze([...cities,...regions,...abstract,...generative].map((entry)=>Object.freeze(entry))));
  if(schemeOrder)generative.sort((a,b)=>Number(b.scheme===scheme)-Number(a.scheme===scheme)||(a.ordinal??0)-(b.ordinal??0));
  return [...cities,...regions,...abstract,...generative];
}
export function catalogImage(id:CatalogImageId,look:LookId):CatalogImage|null {
  return catalogForLook(look,false).find((entry)=>entry.id===id)??null;
}
export function defaultCatalogImage(seed:string,look:LookId):CatalogImage {
  const options=catalogForLook(look,false);
  return options[fnv1a32(seed)%options.length];
}
