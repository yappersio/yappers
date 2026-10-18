import type { MobileSpaceSwitchContext, MobileSpaceSwitch } from "../../../theme/mobileKit";
import { titleTextLang } from "../../../theme/userTextLang";
import { cachedMobileWorld } from "../../../ui/portal/mobileSwitchArt";

/** The desktop's split-door poster, fitted to the phone. No animated masks or paint. */
export function spaceSwitch({ layer, to, arrived }: MobileSpaceSwitchContext): MobileSpaceSwitch {
  const doc=layer.ownerDocument;
  layer.classList.add("mobile-relay-switch");
  const cover=doc.createElement("div");cover.className="mobile-relay-switch-cover";
  const art=cachedMobileWorld(doc,to.place);if(art)cover.append(art);
  const doors=["left","right"].map(side=>{const door=doc.createElement("div");door.className=`mobile-relay-switch-door ${side}`;layer.append(door);return door;});
  const title=doc.createElement("div");title.className="mobile-relay-switch-title";title.textContent=to.label;title.lang=titleTextLang(to.label)??"en";
  layer.append(cover,title);
  const options={duration:240,easing:"cubic-bezier(.16,1,.3,1)",fill:"both" as const};
  const close=doors.map((door,index)=>door.animate([{transform:`translateX(${index===0?'-100%':'100%'})`},{transform:"translateX(0)"}],options));
  const poster=cover.animate([{opacity:0},{opacity:1}],{...options,delay:190,duration:100});
  const caption=title.animate([{transform:"translateY(8px)",opacity:0},{transform:"translateY(0)",opacity:1}],{...options,delay:120});
  const done=Promise.all([arrived,poster.finished,caption.finished,...close.map(a=>a.finished)]).then(async()=>{
    await Promise.all([cover.animate([{opacity:1},{opacity:0}],{...options,duration:200}).finished,
      title.animate([{opacity:1},{opacity:0}],{...options,duration:160}).finished,
      ...doors.map((door,index)=>door.animate([{transform:"translateX(0)"},{transform:`translateX(${index===0?'-100%':'100%'})`}],{...options,duration:200}).finished)]);
  });
  return {coverAt:240,done};
}
