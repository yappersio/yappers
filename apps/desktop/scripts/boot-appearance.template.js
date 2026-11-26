// design-system 2.4; parity: bootParity.test.ts
((w,d)=>{
let L=__HUB_LOOK_IDS__,
E={schemePreference:"system light dark",material:"glass tinted solid",motion:"system full reduced",portals:"full quick off",ambient:"on low off",density:"comfortable compact"},
D={version:1,selection:{kind:"auto",day:L[0],night:L[1]},autoTuned:{material:!1,ambient:!1},pickedAt:null},
g=D,s,k,p,t,Y=Object.keys,
R=v=>v&&typeof v=="object"&&!Array.isArray(v),
K=(v,k)=>{let o=Y(v);return o.length==k.length&&k.every(x=>o.includes(x))},
O=(v,a)=>typeof v=="string"&&a.includes(v),
M=q=>{try{return w.matchMedia("("+q+")").matches}catch(e){}};
for(k in E)D[k]=E[k].split(" ")[0];
try{t=w.localStorage;s=t.getItem("yappers.active-slot.v1");k=/^[\da-f]{16}$/.test(s)&&"a."+s+".";s=k&&t.getItem(k+"hub.appearance.v1");if(s?.length<2049){p=JSON.parse(s);s=R(p)&&p.selection;
if(R(p)&&K(p,Y(D))&&p.version===1&&R(s)&&(s.kind==="fixed"?K(s,["kind","look"])&&O(s.look,L):s.kind==="auto"&&K(s,["kind","day","night"])&&O(s.day,L)&&O(s.night,L))
&&Y(E).every(x=>O(p[x],E[x].split(" ")))&&R(s=p.autoTuned)&&K(s,["material","ambient"])&&[s.material,s.ambient].every(b=>b===!!b)
&&(p.pickedAt==null||Number.isFinite(p.pickedAt)))g=p}}catch(e){}
let n=g.selection,rt=M("prefers-reduced-transparency: reduce"),x=w.devicePixelRatio,
l=n.kind==="fixed"?n.look:M("prefers-color-scheme: dark")?n.night:n.day,
c=l.lastIndexOf("-"),sc=l.slice(c+1),r=d.documentElement,C=r.classList,
mo=g.motion==="system"?M("prefers-reduced-motion: reduce")?"reduced":"full":g.motion,z=mo==="reduced",
o={Scheme:sc,Material:rt||M("forced-colors: active")?"solid":g.material,Motion:mo,
Portals:z?"off":g.portals,Ambient:z?"off":rt&&g.ambient==="on"?"low":g.ambient,Density:g.density};
for(p of[...C])/^hub-(exp|look)-/.test(p)&&C.remove(p);
C.add("hub-exp-"+l.slice(0,c),"hub-look-"+l);
for(p in o)r.dataset["hub"+p]=o[p];
r.style.colorScheme=sc;
r.style.setProperty("--hub-dpr",String(x>0&&x<1/0?x:1));
let T=null;
try{s=k&&t.getItem(k+"hub.theme.v1");if(s?.length<16385){p=JSON.parse(s);
if(R(p)&&p.format===1&&R(p.colours)&&O(p.scheme,["light","dark"])&&p.base+"-"+p.scheme===l)T=p.colours}}catch(e){}
if(T)for(k in T){let v=T[k];
if(/^--hub-[a-z0-9-]+$/.test(k)&&typeof v=="string"&&v.length<513&&/^[\x20-\x7e]+$/.test(v)&&!/[;{}<>\\!]/i.test(v)&&!/url\(|attr\(|image-set\(/i.test(v)&&v.replace(/var\(\s*--hub-[a-z0-9-]+\s*\)/g,"").indexOf("var(")<0)r.style.setProperty(k,v)}
})(window,document);
