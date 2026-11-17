// design-system 2.4; parity: bootParity.test.ts
((w,d)=>{
let L=__HUB_LOOK_IDS__,
E={schemePreference:"system light dark",material:"glass tinted solid",motion:"system full reduced",portals:"full quick off",ambient:"on low off",density:"comfortable compact"},
D={version:4,selection:{kind:"auto",day:L[0],night:L[1]},autoTuned:{material:!1,ambient:!1},pickedAt:null,terminalColors:{ink:"#000000",paper:"#ffffff"}},
g=D,s,k,p,t,Y=Object.keys,
R=v=>v&&typeof v=="object",
K=(v,k)=>{let o=Y(v);return o.length==k.length&&k.every(x=>o.includes(x))},
O=(v,a)=>typeof v=="string"&&a.includes(v),
V=h=>[1,3,5].reduce((s,x,i)=>{let c=parseInt(h.slice(x,x+2),16)/255;return s+[.2126,.7152,.0722][i]*(c<=.04045?c/12.92:((c+.055)/1.055)**2.4)},.05),
T=v=>R(v)&&K(v,["ink","paper"])&&[v.ink,v.paper].every(x=>typeof x=="string"&&/^#[\da-f]{6}$/i.test(x))&&Math.max(V(v.ink),V(v.paper))/Math.min(V(v.ink),V(v.paper))>=7,
M=q=>{try{return w.matchMedia("("+q+")").matches}catch(e){}};
for(k in E)D[k]=E[k].split(" ")[0];
try{s=w.localStorage.getItem("hub.appearance.v4");
if(s!==null&&s.length<2049){p=JSON.parse(s);t=R(p)&&p.selection;
if(R(p)&&K(p,Y(D))&&p.version===4&&R(t)&&(t.kind==="fixed"?K(t,["kind","look"])&&O(t.look,L):t.kind==="auto"&&K(t,["kind","day","night"])&&O(t.day,L)&&O(t.night,L))
&&T(p.terminalColors)&&Y(E).every(x=>O(p[x],E[x].split(" ")))&&R(t=p.autoTuned)&&K(t,["material","ambient"])&&[t.material,t.ambient].every(b=>b===!!b)
&&(p.pickedAt===null||Number.isFinite(p.pickedAt)))g=p}}catch(e){}
let n=g.selection,rt=M("prefers-reduced-transparency: reduce"),x=w.devicePixelRatio,
l=n.kind==="fixed"?n.look:M("prefers-color-scheme: dark")?n.night:n.day,
c=l.lastIndexOf("-"),sc=l.slice(c+1),r=d.documentElement,C=r.classList,
mo=g.motion==="system"?M("prefers-reduced-motion: reduce")?"reduced":"full":g.motion,z=mo==="reduced",
o={Scheme:sc,Material:rt||M("forced-colors: active")?"solid":g.material,Motion:mo,
Portals:z?"off":g.portals,Ambient:z?"off":rt&&g.ambient==="on"?"low":g.ambient,Density:g.density};
for(k of[...C])/^hub-(exp|look)-/.test(k)&&C.remove(k);
C.add("hub-exp-"+l.slice(0,c),"hub-look-"+l);
for(k in o)r.dataset["hub"+k]=o[k];
r.style.colorScheme=sc;
for(k of["ink","paper"])r.style.setProperty("--hub-terminal-"+k,g.terminalColors[k].toLowerCase());
r.style.setProperty("--hub-dpr",String(x>0&&x<1/0?x:1))
})(window,document);
