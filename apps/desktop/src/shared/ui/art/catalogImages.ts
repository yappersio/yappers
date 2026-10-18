import type { LookId } from "../../theme/experiences";
import { artworkSources } from "./artworkDecoder";
import { CATALOG_SIZE,catalogImage,type CatalogImageId } from "./catalogModel";

// Full files are separate lazy chunks. The eager map imports only small thumbnail URLs.
const full=import.meta.glob<string>(["../../../assets/backdrops/**/*.avif","!../../../assets/backdrops/thumbs/**/*.avif"],{query:"?url",import:"default"});
const thumbs=import.meta.glob<string>("../../../assets/backdrops/thumbs/**/*.avif",{query:"?url",import:"default",eager:true});
const mids=import.meta.glob<string>("../../../assets/backdrops/mid/**/*.webp",{query:"?url",import:"default",eager:true});
const prefix="../../../assets/backdrops/";
export function catalogThumbnail(id:CatalogImageId,look:LookId):string|null {
  const image=catalogImage(id,look);return image===null?null:thumbs[prefix+image.thumbnail]??null;
}
export async function catalogSource(id:CatalogImageId,look:LookId):Promise<string> {
  const image=catalogImage(id,look);
  const load=image===null?undefined:full[prefix+image.asset];
  if(load===undefined)throw new Error("Unavailable catalog image");
  return load();
}
/** The pool owns masters; a borrow lasts across the caller's entire async use. */
export async function withCatalogImage<T>(id:CatalogImageId,look:LookId,use:(master:HTMLImageElement)=>T|Promise<T>,small=false):Promise<T> {
  const url=small?catalogThumbnail(id,look):await catalogSource(id,look);
  if(url===null)throw new Error("Unavailable catalog thumbnail");
  return artworkSources.withArtwork(url,use);
}
export function catalogCoverCrop(width:number,height:number) {
  if(!Number.isFinite(width)||width<=0||!Number.isFinite(height)||height<=0)throw new RangeError("Invalid catalog box");
  const scale=Math.max(width/CATALOG_SIZE.w,height/CATALOG_SIZE.h);
  const sw=width/scale,sh=height/scale;
  return {sx:(CATALOG_SIZE.w-sw)/2,sy:(CATALOG_SIZE.h-sh)/2,sw,sh};
}
/** The catalog thumbnails' width: a card drawn wider than this (in device pixels) takes the mid size. */
export const CATALOG_THUMB_WIDTH = 320;

/**
 * The 800 px WebP of a catalog image (scripts/build-backdrop-mids.mjs), for cards drawn wider than a
 * thumbnail (#42): sharp at 2x on a dashboard card, and no device ever decodes the 2944 px original
 * into an <img> (~35 MB of bitmap, the phone's memory-kill class of problem).
 */
export function catalogMidUrl(id:CatalogImageId,look:LookId):string|null {
  const image=catalogImage(id,look);
  return image===null?null:mids[prefix+"mid/"+image.asset.replace(/\.avif$/u,".webp")]??null;
}

/** An owned resize. Only this result can be closed or transferred by a caller. */
export function catalogBitmap(id:CatalogImageId,look:LookId,width:number,height:number):Promise<ImageBitmap> {
  const crop=catalogCoverCrop(width,height);
  return withCatalogImage(id,look,(master)=>createImageBitmap(master,crop.sx*master.naturalWidth/CATALOG_SIZE.w,crop.sy*master.naturalHeight/CATALOG_SIZE.h,crop.sw*master.naturalWidth/CATALOG_SIZE.w,crop.sh*master.naturalHeight/CATALOG_SIZE.h,{
    resizeWidth:Math.max(1,Math.round(width)),resizeHeight:Math.max(1,Math.round(height)),resizeQuality:"high",
  }),width<=320&&height<=180);
}
