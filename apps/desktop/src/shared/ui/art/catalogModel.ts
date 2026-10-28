// Device-local catalog identity. No URL import or source decode occurs in this model.
// The catalog is look-independent: every image can be chosen in every look, and an id names one
// picture in one set. Each look defaults to the image that matches its website art.
import { LOOKS, type ExperienceId, type LookId, type Scheme } from "../../theme/experiences";
import { fnv1a32 } from "./seed";
import { expandedArtChoices } from "./expandedArtChoices";

export const CATALOG_REVISION = "2c6e1b0a9d47";
export const CATALOG_SIZE = { w:2944,h:1648 } as const;
export const CATALOG_IDS = [
  "sky-cologne", "sky-copenhagen", "sky-istanbul", "sky-london", "sky-miami", "sky-new-york",
  "sky-paris", "sky-rio-de-janeiro", "sky-rome", "sky-sydney", "sky-vienna", "sky-abstract-01",
  "sky-abstract-02", "sky-abstract-03", "sky-abstract-04", "sky-abstract-05", "sky-abstract-06",
  "sky-abstract-07", "sky-abstract-08", "sky-abstract-09", "sky-abstract-10",
  "sky-abstract-11", "sky-abstract-12", "sky-abstract-13", "sky-abstract-14",
  "night-cologne", "night-copenhagen", "night-istanbul", "night-london",
  "night-miami", "night-new-york", "night-paris", "night-rio-de-janeiro", "night-rome",
  "night-sydney", "night-vienna", "night-abstract-01", "night-abstract-02", "night-abstract-03",
  "night-abstract-04", "night-abstract-05", "night-abstract-06", "night-abstract-07",
  "night-abstract-08", "night-abstract-09", "night-abstract-10", "night-abstract-11",
  "lens-abstract-01", "lens-abstract-02", "lens-abstract-03", "lens-abstract-04",
  "lens-abstract-05", "lens-abstract-06", "lens-abstract-07", "lens-abstract-08",
  "lens-abstract-09", "lens-abstract-10", "lens-abstract-11", "lens-abstract-12",
  "lens-abstract-13", "horizon-region-america", "horizon-region-anatolia",
  "horizon-region-antarctica", "horizon-region-australia", "horizon-region-europe",
  "horizon-abstract-01", "horizon-abstract-02", "horizon-abstract-03", "horizon-abstract-04",
  "horizon-abstract-05", "horizon-abstract-06", "horizon-abstract-07", "horizon-abstract-08",
  "horizon-abstract-09", "horizon-abstract-10", "horizon-abstract-11", "horizon-abstract-12",
  "horizon-abstract-13", "pixel-cologne", "pixel-copenhagen", "pixel-istanbul", "pixel-london",
  "pixel-miami", "pixel-new-york", "pixel-paris", "pixel-rio-de-janeiro", "pixel-rome",
  "pixel-sydney", "pixel-vienna", "pixel-abstract-01", "pixel-abstract-02", "pixel-abstract-03",
  "pixel-abstract-04", "pixel-abstract-05", "pixel-abstract-06", "pixel-abstract-07",
  "pixel-abstract-08", "pixel-abstract-09", "pixel-abstract-10", "pixel-abstract-11",
  "pixel-abstract-12", "relay-cologne", "relay-copenhagen", "relay-istanbul", "relay-london",
  "relay-miami", "relay-new-york", "relay-paris", "relay-rio-de-janeiro", "relay-rome",
  "relay-sydney", "relay-vienna", "relay-abstract-01", "relay-abstract-02", "relay-abstract-03",
  "relay-abstract-04", "relay-abstract-05", "relay-abstract-06", "relay-abstract-07",
  "relay-abstract-08", "relay-abstract-09", "relay-abstract-10", "relay-abstract-11",
  "relay-abstract-12", "relay-abstract-13", "relay-abstract-14", "relay-abstract-15",
  "relay-abstract-16", "relay-abstract-17", "generative-01", "generative-02", "generative-03",
  "generative-04", "generative-05", "generative-06", "generative-07", "generative-08",
  "generative-09", "generative-10", "generative-11", "generative-12", "generative-13",
  "generative-14", "generative-15", "generative-16", "generative-17", "generative-18",
  "generative-19", "generative-20",
] as const;
export type CatalogImageId = (typeof CATALOG_IDS)[number];
/** An image set: one look's folder, or `shared` (the look-neutral abstracts). */
export type CatalogSet = ExperienceId | "shared";
export type CatalogKind = "city" | "region" | "abstract";
/** The point kept in frame by a cover crop, as fractions of the image's width and height. */
export interface CatalogFocus { x:number; y:number }
export interface CatalogImage {
  id:CatalogImageId; set:CatalogSet; kind:CatalogKind; asset:string; thumbnail:string; focus:CatalogFocus;
  /** A city or region key (`backdrops.names`), or the abstract's number. */
  name?:string; ordinal?:number;
  /** Shared abstracts only: the scheme the image was made for. */
  scheme?:Scheme;
}

/**
 * Whether a set's full-size backdrops are softened (owner, 2026-10-22: about 2 CSS px hides
 * generation artifacts). Pixel art stays crisp wherever it is shown; thumbnails never soften.
 */
export const SET_SOFTENED: Readonly<Record<CatalogSet,boolean>> = {
  sky:true, night:true, lens:true, horizon:true, pixel:false, relay:true, shared:true,
};
/** The blur radius of a softened backdrop, in CSS px. */
export const SOFTEN_CSS_PX = 2;

/** Each look's default: the catalog picture its website art shows (light Open Sky: the same family). */
export const LOOK_DEFAULT_IMAGE: Readonly<Record<LookId,CatalogImageId>> = {
  "sky-light":"sky-abstract-01", "sky-dark":"sky-abstract-03", "night-dark":"night-new-york",
  "lens-light":"lens-abstract-07", "lens-dark":"lens-abstract-07", "horizon-dark":"horizon-abstract-03",
  "pixel-light":"pixel-istanbul", "pixel-dark":"pixel-abstract-08", "relay-dark":"relay-miami",
};

// Focal points, chosen by eye: a phone's portrait crop keeps about a quarter of the width.
const FOCUS:Partial<Record<CatalogImageId,CatalogFocus>> = {
  "sky-abstract-01":{x:.55,y:.5}, "sky-abstract-02":{x:.72,y:.5}, "sky-abstract-03":{x:.68,y:.45},
  "sky-abstract-08":{x:.30,y:.46}, "sky-abstract-09":{x:.73,y:.46},
  "sky-abstract-10":{x:.48,y:.46}, "sky-abstract-11":{x:.22,y:.46},
  "sky-abstract-12":{x:.80,y:.46}, "sky-abstract-13":{x:.54,y:.46},
  "sky-abstract-14":{x:.48,y:.46},
  "sky-abstract-06":{x:.45,y:.5}, "sky-copenhagen":{x:.55,y:.5}, "sky-istanbul":{x:.62,y:.5},
  "sky-london":{x:.4,y:.5}, "sky-miami":{x:.6,y:.5}, "sky-new-york":{x:.48,y:.5}, "sky-paris":{x:.3,y:.5},
  "sky-rio-de-janeiro":{x:.44,y:.5}, "sky-rome":{x:.6,y:.5}, "sky-sydney":{x:.44,y:.55}, "sky-vienna":{x:.15,y:.5},
  "night-abstract-03":{x:.6,y:.5}, "night-abstract-04":{x:.55,y:.5}, "night-abstract-05":{x:.42,y:.5},
  "night-abstract-06":{x:.55,y:.5}, "night-abstract-09":{x:.28,y:.5}, "night-abstract-11":{x:.45,y:.5},
  "night-cologne":{x:.66,y:.5}, "night-copenhagen":{x:.3,y:.5}, "night-london":{x:.6,y:.5},
  "night-miami":{x:.4,y:.5}, "night-new-york":{x:.48,y:.5}, "night-rio-de-janeiro":{x:.55,y:.5},
  "night-rome":{x:.62,y:.5}, "night-sydney":{x:.3,y:.5},
  "lens-abstract-01":{x:.55,y:.5}, "lens-abstract-02":{x:.38,y:.5}, "lens-abstract-03":{x:.62,y:.5},
  "lens-abstract-04":{x:.62,y:.5}, "lens-abstract-05":{x:.4,y:.5}, "lens-abstract-06":{x:.4,y:.5},
  "lens-abstract-08":{x:.45,y:.5}, "lens-abstract-10":{x:.55,y:.6}, "lens-abstract-11":{x:.48,y:.5},
  "lens-abstract-12":{x:.4,y:.5}, "lens-abstract-13":{x:.48,y:.5},
  "horizon-abstract-01":{x:.6,y:.5}, "horizon-abstract-02":{x:.45,y:.5}, "horizon-abstract-03":{x:.4,y:.5},
  "horizon-abstract-04":{x:.55,y:.5}, "horizon-abstract-05":{x:.55,y:.5}, "horizon-abstract-06":{x:.55,y:.5},
  "horizon-abstract-07":{x:.4,y:.45}, "horizon-abstract-08":{x:.45,y:.5}, "horizon-abstract-09":{x:.45,y:.45},
  "horizon-region-america":{x:.55,y:.5}, "horizon-region-anatolia":{x:.4,y:.5}, "horizon-region-europe":{x:.4,y:.5},
  "pixel-abstract-01":{x:.55,y:.5}, "pixel-abstract-03":{x:.55,y:.5}, "pixel-abstract-05":{x:.4,y:.5},
  "pixel-abstract-06":{x:.48,y:.5}, "pixel-abstract-08":{x:.3,y:.5}, "pixel-abstract-10":{x:.45,y:.5},
  "pixel-abstract-12":{x:.35,y:.5}, "pixel-cologne":{x:.85,y:.5}, "pixel-copenhagen":{x:.15,y:.5},
  "pixel-istanbul":{x:.15,y:.5}, "pixel-london":{x:.14,y:.5}, "pixel-miami":{x:.37,y:.5},
  "pixel-new-york":{x:.23,y:.5}, "pixel-paris":{x:.3,y:.5}, "pixel-rio-de-janeiro":{x:.14,y:.5},
  "pixel-rome":{x:.76,y:.5}, "pixel-sydney":{x:.12,y:.5}, "pixel-vienna":{x:.3,y:.5},
  "relay-abstract-01":{x:.4,y:.5}, "relay-abstract-02":{x:.45,y:.5}, "relay-abstract-03":{x:.55,y:.5},
  "relay-abstract-04":{x:.6,y:.5}, "relay-abstract-05":{x:.35,y:.5}, "relay-abstract-07":{x:.4,y:.5},
  "relay-abstract-08":{x:.3,y:.5}, "relay-abstract-11":{x:.4,y:.5}, "relay-abstract-12":{x:.55,y:.5},
  "relay-abstract-13":{x:.4,y:.5}, "relay-abstract-14":{x:.55,y:.5}, "relay-abstract-15":{x:.6,y:.5},
  "relay-abstract-16":{x:.45,y:.5}, "relay-abstract-17":{x:.4,y:.5}, "relay-cologne":{x:.45,y:.5},
  "relay-copenhagen":{x:.4,y:.5}, "relay-istanbul":{x:.6,y:.5}, "relay-london":{x:.43,y:.5},
  "relay-miami":{x:.55,y:.5}, "relay-paris":{x:.7,y:.5}, "relay-rio-de-janeiro":{x:.4,y:.5},
  "relay-sydney":{x:.45,y:.5},
  "generative-07":{x:.4,y:.5}, "generative-08":{x:.3,y:.5}, "generative-09":{x:.35,y:.5},
  "generative-10":{x:.45,y:.5}, "generative-19":{x:.3,y:.5}, "generative-20":{x:.35,y:.5},
};
const CENTRE:CatalogFocus = Object.freeze({x:.5,y:.5});

function entry(id:CatalogImageId):CatalogImage {
  const shared=id.startsWith("generative-");
  const set=(shared?"shared":id.slice(0,id.indexOf("-"))) as CatalogSet;
  const stem=shared?id:id.slice(set.length+1);
  const number=/^(?:abstract|generative)-(\d\d)$/u.exec(stem);
  const region=/^region-(.+)$/u.exec(stem);
  const kind:CatalogKind=number!==null?"abstract":region!==null?"region":"city";
  const ordinal=number===null?undefined:Number(number[1]);
  return Object.freeze({
    id, set, kind, asset:`${set}/${stem}.avif`, thumbnail:`thumbs/${set}/${stem}.avif`, focus:FOCUS[id]??CENTRE,
    ...(kind==="city"?{name:stem}:kind==="region"?{name:region![1]}:{ordinal}),
    ...(shared?{scheme:(ordinal??0)<=12?"dark":"light"}:{}),
  } satisfies CatalogImage);
}

/** Every built-in image, in set order: cities, regions, then abstracts. */
export const CATALOG:readonly CatalogImage[] = Object.freeze(CATALOG_IDS.map(entry));
const byId=new Map(CATALOG.map((image)=>[image.id,image]));

export function isCatalogImageId(input:unknown):input is CatalogImageId {
  return typeof input==="string"&&byId.has(input as CatalogImageId);
}
export function catalogImage(id:CatalogImageId):CatalogImage {
  return byId.get(id)!;
}
export function catalogSet(set:CatalogSet):readonly CatalogImage[] {
  return CATALOG.filter((image)=>image.set===set);
}
/** The look's own set. */
export function lookSet(look:LookId):CatalogSet {
  return LOOKS[look].experience;
}
/**
 * A stable image of the look's own set for `seed` (a Space or an account without a choice);
 * with `kind`, only of that kind (Open Sky's Spaces: its abstracts, never a city).
 */
export function seededCatalogImage(seed:string,look:LookId,kind?:CatalogKind):CatalogImageId {
  const options=catalogSet(lookSet(look)).filter((image)=>kind===undefined||image.kind===kind);
  const sky = lookSet(look) === "sky";
  const assigned = sky && kind === "abstract" ? expandedArtChoices.getState().sky?.[seed] : undefined;
  if (assigned !== undefined) return options[assigned].id;
  const original = sky ? options.filter((image) => image.kind !== "abstract" || image.ordinal! <= 7)
    : options;
  return original[fnv1a32(seed)%original.length].id;
}
