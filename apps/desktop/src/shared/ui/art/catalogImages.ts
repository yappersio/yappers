import type { LookId } from "../../theme/experiences";
import { artworkSources } from "./artworkDecoder";
import { CATALOG_SIZE,catalogImage,type CatalogImageId } from "./catalogModel";

// Full files are separate lazy chunks. The eager map imports only small thumbnail URLs.
const full=import.meta.glob<string>(["../../../assets/backdrops/**/*.avif","!../../../assets/backdrops/thumbs/**/*.avif"],{query:"?url",import:"default"});
const thumbs=import.meta.glob<string>("../../../assets/backdrops/thumbs/**/*.avif",{query:"?url",import:"default",eager:true});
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
/** The catalog thumbnails' width: a card drawn wider than this (in device pixels) asks for a picture. */
export const CATALOG_THUMB_WIDTH = 320;
const PICTURE_STEP = 160;
const PICTURE_MAX = 1280;
const PICTURE_CACHE = 48;
const pictures = new Map<string, Promise<string>>();

/**
 * A catalog image resized from its full file to `width` device pixels (rounded up to a 160 px step,
 * at most 1280), as a WebP object URL: a card gets a sharp picture without decoding the 2944 px
 * master into every <img> (#42). Bounded; the oldest picture leaves first.
 */
export function catalogPictureUrl(id:CatalogImageId,look:LookId,width:number):Promise<string> {
  const px=Math.min(PICTURE_MAX,Math.max(PICTURE_STEP,Math.ceil(width/PICTURE_STEP)*PICTURE_STEP));
  const key=`${look}:${id}:${px}`;
  const held=pictures.get(key);
  if(held!==undefined)return held;
  const height=Math.round(px*CATALOG_SIZE.h/CATALOG_SIZE.w);
  const made=catalogBitmap(id,look,px,height).then((bitmap)=>new Promise<string>((resolve,reject)=>{
    const canvas=document.createElement("canvas");canvas.width=bitmap.width;canvas.height=bitmap.height;
    canvas.getContext("2d")?.drawImage(bitmap,0,0);bitmap.close();
    canvas.toBlob((blob)=>blob===null?reject(new Error("Catalog picture failed")):resolve(URL.createObjectURL(blob)),"image/webp",0.86);
  }));
  made.catch(()=>pictures.delete(key));
  pictures.set(key,made);
  if(pictures.size>PICTURE_CACHE){
    const [oldest]=pictures.keys();
    const evicted=oldest===undefined?undefined:pictures.get(oldest);
    if(oldest!==undefined)pictures.delete(oldest);
    // An <img> that already shows it keeps its decoded picture.
    void evicted?.then((url)=>URL.revokeObjectURL(url),()=>undefined);
  }
  return made;
}

/** An owned resize. Only this result can be closed or transferred by a caller. */
export function catalogBitmap(id:CatalogImageId,look:LookId,width:number,height:number):Promise<ImageBitmap> {
  const crop=catalogCoverCrop(width,height);
  return withCatalogImage(id,look,(master)=>createImageBitmap(master,crop.sx*master.naturalWidth/CATALOG_SIZE.w,crop.sy*master.naturalHeight/CATALOG_SIZE.h,crop.sw*master.naturalWidth/CATALOG_SIZE.w,crop.sh*master.naturalHeight/CATALOG_SIZE.h,{
    resizeWidth:Math.max(1,Math.round(width)),resizeHeight:Math.max(1,Math.round(height)),resizeQuality:"high",
  }),width<=320&&height<=180);
}
