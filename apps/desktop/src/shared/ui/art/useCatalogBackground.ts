import { useEffect,useRef,type RefObject } from "react";
import { observeHeaderImage,type HeaderImageSource } from "./artworkHeaderCrop";
import { catalogSource } from "./catalogImages";
import { CATALOG_SIZE,SET_SOFTENED,SOFTEN_CSS_PX,catalogImage,type CatalogImageId } from "./catalogModel";
/**
 * The element's picture (an `<img>`'s source, else its CSS background): the full image, decoded
 * once and drawn at the element's device size around its focal point. `backdrop` softens a
 * full-size backdrop (never a card or banner). The adopted URL lease is kept until the next URL is
 * installed synchronously.
 */
export function useCatalogBackground(ref:RefObject<HTMLElement|null>,id:CatalogImageId,dpr:number,backdrop=false):void {
  const owner=useRef<ReturnType<typeof observeHeaderImage>|null>(null);
  useEffect(()=>()=>{owner.current?.dispose();owner.current=null;},[ref]);
  useEffect(()=>{
    const element=ref.current;let current=true;
    if(element===null)return;
    void catalogSource(id).then((url)=>{
      if(!current||ref.current!==element)return;
      const image=catalogImage(id);
      const source:HeaderImageSource={source:url,sourceWidth:CATALOG_SIZE.w,sourceHeight:CATALOG_SIZE.h,dpr,fit:"cover",
        framing:{positionX:image.focus.x,positionY:image.focus.y,displayHeight:1},soften:backdrop&&SET_SOFTENED[image.set]?SOFTEN_CSS_PX:0};
      const install=element instanceof HTMLImageElement?(next:string)=>{element.src=next;}:(next:string)=>{element.style.backgroundImage=`url(${JSON.stringify(next)})`;};
      if(owner.current===null)owner.current=observeHeaderImage(element,source,install);
      else owner.current.update(source);
    },()=>undefined);
    return ()=>{current=false;};
  },[ref,id,dpr,backdrop]);
}
