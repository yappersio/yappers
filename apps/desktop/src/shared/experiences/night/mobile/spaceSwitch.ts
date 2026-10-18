import type { MobileSpaceSwitchContext, MobileSpaceSwitch } from "../../../theme/mobileKit";
import { titleTextLang } from "../../../theme/userTextLang";
import { cachedMobileWorld } from "../../../ui/portal/mobileSwitchArt";

/** Night's ring flight: station window to destination, with a platform sign. */
export function spaceSwitch({ layer, to, origin, arrived }: MobileSpaceSwitchContext): MobileSpaceSwitch {
  const doc=layer.ownerDocument,w=doc.defaultView!.innerWidth,h=doc.defaultView!.innerHeight;
  layer.classList.add("mobile-night-switch");
  const cover=doc.createElement("div");cover.className="mobile-night-switch-cover";
  const art=cachedMobileWorld(doc,to.place);if(art)cover.append(art);
  const ring=doc.createElement("div");ring.className="mobile-night-switch-ring";
  const title=doc.createElement("div");title.className="mobile-night-switch-title";title.textContent=to.label;title.lang=titleTextLang(to.label)??"en";
  layer.append(cover,ring,title);
  const x=origin?origin.left+origin.width/2:w/2,y=origin?origin.top+origin.height/2:h*.75;
  const pose=(cx:number,cy:number,scale:number)=>`translate3d(${cx-40}px,${cy-40}px,0) scale(${scale})`;
  const options={duration:300,easing:"cubic-bezier(.16,1,.3,1)",fill:"both" as const};
  const flight=ring.animate([{transform:pose(x,y,.6),opacity:1},{transform:pose(w/2,h*.42,3),opacity:1}],options);
  const picture=cover.animate([{opacity:0},{opacity:1}],{...options,delay:100,duration:200});
  const sign=title.animate([{transform:"translateY(12px)",opacity:0},{transform:"translateY(0)",opacity:1}],{...options,delay:140,duration:160});
  const done=Promise.all([arrived,flight.finished,picture.finished,sign.finished]).then(async()=>{
    await Promise.all([ring.animate([{transform:pose(w/2,h*.42,3),opacity:1},{transform:pose(w/2,h*.42,16),opacity:0}],{...options,duration:240}).finished,
      cover.animate([{opacity:1},{opacity:0}],{...options,duration:240}).finished,
      title.animate([{opacity:1},{opacity:0}],{...options,duration:200}).finished]);
  });
  return {coverAt:240,done};
}
