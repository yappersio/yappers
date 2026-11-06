import { effects } from "../portal/effectsClient";
import { artworkSources } from "./artworkDecoder";
import { coverPosition } from "./artworkHeaderCrop";
import { CATALOG_SIZE,SET_SOFTENED,catalogImage,type CatalogFocus,type CatalogImageId } from "./catalogModel";

// Full files are separate lazy chunks. The eager map imports only small thumbnail URLs.
const full=import.meta.glob<string>([
  "../../../assets/backdrops/**/*.{avif,svg}","!../../../assets/backdrops/thumbs/**"],
  {query:"?url",import:"default"});
const thumbs=import.meta.glob<string>([
  "../../../assets/backdrops/thumbs/**/*.avif","../../../assets/backdrops/**/*.svg"],
  {query:"?url",import:"default",eager:true});
const prefix="../../../assets/backdrops/";
/** The 320 px thumbnail: picker cards and small previews only. */
export function catalogThumbnail(id:CatalogImageId):string {
  return thumbs[prefix+catalogImage(id).thumbnail];
}
export function catalogSource(id:CatalogImageId):Promise<string> {
  return full[prefix+catalogImage(id).asset]();
}
/** The pool owns masters; a borrow lasts across the caller's entire async use. */
export async function withCatalogImage<T>(id:CatalogImageId,use:(master:HTMLImageElement)=>T|Promise<T>,small=false):Promise<T> {
  return artworkSources.withArtwork(small?catalogThumbnail(id):await catalogSource(id),use);
}
/** The source rectangle (in catalog units) a `width` x `height` box shows, keeping `focus` in frame. */
export function catalogCoverCrop(width:number,height:number,focus:CatalogFocus={x:.5,y:.5}) {
  if(!Number.isFinite(width)||width<=0||!Number.isFinite(height)||height<=0)throw new RangeError("Invalid catalog box");
  const scale=Math.max(width/CATALOG_SIZE.w,height/CATALOG_SIZE.h);
  const sw=width/scale,sh=height/scale;
  return {sx:coverPosition(focus.x,sw/CATALOG_SIZE.w)*(CATALOG_SIZE.w-sw),sy:coverPosition(focus.y,sh/CATALOG_SIZE.h)*(CATALOG_SIZE.h-sh),sw,sh};
}

/**
 * An owned, cover-cropped resize; only this result can be closed or transferred by a caller.
 * `soften` is the blur radius in output pixels for a full-size backdrop (0 for none). The blur is
 * baked once here, in the effects worker with stretched edges, so no frame pays for it and no soft
 * border shows; a set that never softens (Pixel) ignores it.
 */
export async function catalogBitmap(id:CatalogImageId,width:number,height:number,soften=0):Promise<ImageBitmap> {
  if(await effects.supported())return catalogBitmapInWorker(id,width,height,soften);
  const image=catalogImage(id);const crop=catalogCoverCrop(width,height,image.focus);
  const w=Math.max(1,Math.round(width)),h=Math.max(1,Math.round(height));
  const bitmap=await withCatalogImage(id,(master)=>createImageBitmap(master,crop.sx*master.naturalWidth/CATALOG_SIZE.w,crop.sy*master.naturalHeight/CATALOG_SIZE.h,crop.sw*master.naturalWidth/CATALOG_SIZE.w,crop.sh*master.naturalHeight/CATALOG_SIZE.h,{
    resizeWidth:w,resizeHeight:h,resizeQuality:"high",
  }),width<=320&&height<=180);
  if(soften<=0||!SET_SOFTENED[image.set])return bitmap;
  return effects.bake({kind:"blur",width:w,height:h,downscale:1,radius:soften,output:"full"},[bitmap]);
}

/**
 * The same picture, decoded, cropped, resized and softened in the effects worker (0.0.1 test #54):
 * the main thread never decodes a full master nor holds one in the source pool.
 */
async function catalogBitmapInWorker(id:CatalogImageId,width:number,height:number,soften:number):Promise<ImageBitmap> {
  const image=catalogImage(id);const crop=catalogCoverCrop(width,height,image.focus);
  const small=width<=320&&height<=180;
  const url=new URL(small?catalogThumbnail(id):await catalogSource(id),document.baseURI).href;
  return effects.decode({source:url,width:Math.max(1,Math.round(width)),height:Math.max(1,Math.round(height)),
    crop:{x:crop.sx/CATALOG_SIZE.w,y:crop.sy/CATALOG_SIZE.h,w:crop.sw/CATALOG_SIZE.w,h:crop.sh/CATALOG_SIZE.h},
    soften:SET_SOFTENED[image.set]?Math.max(0,soften):0});
}
