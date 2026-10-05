import { useEffect,useRef,type RefObject } from "react";
import type { LookId } from "../../theme/experiences";
import { observeHeaderImage,type HeaderImageSource } from "./artworkHeaderCrop";
import { catalogSource } from "./catalogImages";
import { CATALOG_SIZE,type CatalogImageId } from "./catalogModel";
/** Keep the currently adopted URL lease until the next URL is installed synchronously. */
export function useCatalogBackground(ref:RefObject<HTMLElement|null>,id:CatalogImageId|null,look:LookId,dpr:number):void {
  const owner=useRef<ReturnType<typeof observeHeaderImage>|null>(null);
  useEffect(()=>()=>{owner.current?.dispose();owner.current=null;},[ref]);
  useEffect(()=>{
    const element=ref.current;let current=true;
    if(element===null||id===null){owner.current?.dispose();owner.current=null;element?.style.removeProperty("background-image");return;}
    void catalogSource(id,look).then((url)=>{
      if(!current||ref.current!==element)return;
      const source:HeaderImageSource={source:url,sourceWidth:CATALOG_SIZE.w,sourceHeight:CATALOG_SIZE.h,dpr,fit:"cover",framing:{positionX:.5,positionY:.5,displayHeight:1}};
      if(owner.current===null)owner.current=observeHeaderImage(element,source,(next)=>{element.style.backgroundImage=`url(${JSON.stringify(next)})`;});
      else owner.current.update(source);
    },()=>undefined);
    return ()=>{current=false;};
  },[ref,id,look,dpr]);
}
