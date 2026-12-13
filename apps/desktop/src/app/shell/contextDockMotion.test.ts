import {trackMorphPresses} from "../../shared/ui/motion/morphOrigin";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {appliedAppearanceStore} from "../../shared/theme/applyAppearance";
import {switchStatusStore} from "../../shared/theme/experienceSwitch";
import {portalStore} from "../../shared/ui/portal/portalStore";
import {contentLayers} from "../../shared/ui/motion/contentLayers";
import {dockExitStyle, dockFlip, dockMeasureStale, dockPanePublished, endAnchored, ContextDockController, type DockBox} from "./contextDockMotion";

class Effect { constructor(readonly target:Element) {} }
class Matrix {
  a=1; d=1; e=0; f=0;
  constructor(value:string) {
    const matrix = /matrix\(([^)]+)\)/.exec(value);
    if (matrix) { const values=matrix[1].split(",").map(Number); [this.a,this.d,this.e,this.f]=[values[0],values[3],values[4],values[5]]; return; }
    const scale=/scale\(([^,]+),\s*([^)]+)\)/.exec(value);
    const translate=/translate\(([^p]+)px,\s*([^p]+)px\)/.exec(value);
    if (scale) { this.a=Number(scale[1]); this.d=Number(scale[2]); }
    if (translate) { this.e=Number(translate[1]); this.f=Number(translate[2]); }
  }
}
class Node {
  children:Node[]=[];
  get childElementCount() {return this.children.length;}
  readonly dataset:Record<string,string>={};
  readonly style={left:"100px",top:"124px",width:"1000px",height:"700px"};
  readonly animations:Handle[]=[];
  readonly listeners=new Map<string,EventListener>();
  isConnected=true; hidden=false; transform="none"; opacity="1"; zoom="1"; reads=0;
  readonly focus=vi.fn();
  constructor(readonly name:string, public box:DockBox, readonly selectors:Map<string,Node>) {}
  get offsetWidth() {return this.box.width;}
  get offsetHeight() {return this.box.height;}
  getBoundingClientRect() {this.reads++;return this.box;}
  querySelector(selector:string) {return this.selectors.get(selector) ?? null;}
  closest() {return this.selectors.get("root") ?? null;}
  contains(node:Node) {return node===this;}
  matches(selector:string) {return selector.includes(`data-part="${this.name}"`);}
  addEventListener(name:string,listener:EventListener) {this.listeners.set(name,listener);}
  removeEventListener(name:string) {this.listeners.delete(name);}
  animate(frames:Keyframe[], options:KeyframeAnimationOptions) {const handle=new Handle(this,frames,options);this.animations.push(handle);return handle;}
}
class Handle {
  readonly effect:Effect;
  playState="paused"; startTime:number|null=null;
  readonly finished:Promise<void>;
  private resolve!:()=>void;
  readonly cancel=vi.fn(() => {this.playState="idle";this.node.transform="none";this.node.opacity="1";this.resolve();});
  constructor(readonly node:Node,readonly frames:Keyframe[],readonly options:KeyframeAnimationOptions) {
    this.effect=new Effect(node as unknown as Element);
    this.finished=new Promise<void>((resolve)=>{this.resolve=resolve;});
  }
  pause() {this.playState="paused";this.node.transform=String(this.frames[0].transform ?? "none");this.node.opacity=String(this.frames[0].opacity ?? 1);}
  play() {this.playState="running";}
  finish() {this.playState="finished";this.node.transform=String(this.frames.at(-1)?.transform ?? "none");this.resolve();}
}
const frames=new Map<number,FrameRequestCallback>();
let frameId=0;
const observers:{callback:(entries:{target:Element;contentRect:{width:number}}[])=>void;observed:Set<Element>;unobserved:Element[]}[]=[];
const mutations:{callback:(entries:{target:Node;type:string}[])=>void}[]=[];
const controllers = new Set<ContextDockController>();
function tick() {const entry=frames.entries().next().value as [number,FrameRequestCallback]|undefined;if(entry){frames.delete(entry[0]);entry[1](100);}}
async function drain() {for(let i=0;i<12;i++)await Promise.resolve();}
function fixture(mode = "docked") {
  const nodes=new Map<string,Node>();
  const root=new Node("root",{left:0,top:0,width:1200,height:900},nodes);
  const stage=new Node("stage",{left:100,top:124,width:1000,height:700},nodes);
  const header=new Node("stage-header",{left:100,top:124,width:1000,height:42},nodes);
  const context=new Node("context",{left:812,top:124,width:290,height:700},nodes);
  nodes.set("root",root);
  nodes.set('[data-scope="shell"][data-part="stage"]',stage);
  const controller=new ContextDockController();
  controllers.add(controller);
  controller.update(root as unknown as HTMLElement,mode,false,false);
  tick(); // The first record waits a frame (the shell's leaf runs before the column's effect).
  function open() {
    controller.mode="docked";
    stage.box.width=700;header.box.width=700;
    nodes.set('[data-scope="shell"][data-part="context"] > [data-scope="sheet"][data-part="content"]',context);
    controller.onDockLayout(context as unknown as HTMLElement,true);
  }
  return {nodes,root,stage,header,context,controller,open};
}
beforeEach(() => {
  frames.clear();observers.length=0;mutations.length=0;portalStore.setState({phase:"idle"});switchStatusStore.setState({phase:"idle"});
  vi.stubGlobal("Element",Node);vi.stubGlobal("HTMLElement",Node);vi.stubGlobal("KeyframeEffect",Effect);vi.stubGlobal("DOMMatrixReadOnly",Matrix);
  vi.stubGlobal("requestAnimationFrame",(callback:FrameRequestCallback)=>{frames.set(++frameId,callback);return frameId;});
  vi.stubGlobal("cancelAnimationFrame",(id:number)=>frames.delete(id));
  vi.stubGlobal("ResizeObserver",class {
    readonly observed=new Set<Element>();readonly unobserved:Element[]=[];
    constructor(callback:(entries:{target:Element;contentRect:{width:number}}[])=>void){observers.push({callback,observed:this.observed,unobserved:this.unobserved});}
    observe(node:Element){this.observed.add(node);}
    unobserve(node:Element){this.observed.delete(node);this.unobserved.push(node);}
    disconnect(){this.observed.clear();}
  });
  vi.stubGlobal("MutationObserver",class {constructor(callback:(entries:{target:Node;type:string}[])=>void){mutations.push({callback});}observe(){}disconnect(){}});
  vi.stubGlobal("window",{addEventListener:vi.fn(),removeEventListener:vi.fn()});
  vi.stubGlobal("document",{activeElement:null,body:null,documentElement:new Node("html",{left:0,top:0,width:1200,height:900},new Map()),timeline:{currentTime:100}});
  vi.stubGlobal("getComputedStyle",(node:Node)=>({transform:node.transform,opacity:node.opacity,zoom:node.zoom,getPropertyValue:(name:string)=>
    name==="--hub-ease-standard"?"linear":name==="--hub-motion-utility"?"260ms":"180ms"}));
});
afterEach(()=>{
  for (const controller of controllers) controller.dispose();
  controllers.clear();
  portalStore.setState({phase:"idle"});
  switchStatusStore.setState({phase:"idle"});
  vi.unstubAllGlobals();
});

describe("Context dock cohort",()=>{
  it("keeps Horizon panels at natural size through repeated page switches during a reveal", () => {
    const f = fixture();
    const body = new Node("body", f.context.box, f.nodes);
    const host = new Node("context-content", f.context.box, f.nodes);
    host.dataset.morphContent = "";
    body.children = [host];
    f.context.children = [body];
    f.nodes.set(':scope > [data-scope="sheet"][data-part="body"]', body);
    const button = new Node("button", { left: 740, top: 130, width: 32, height: 32 }, f.nodes);
    const doc = new Node("document", button.box, f.nodes);
    const stop = trackMorphPresses(doc as unknown as Document);
    vi.spyOn(button, "closest").mockImplementation((selector?: string) =>
      selector?.includes("button") ? button : null);
    const style = getComputedStyle;
    vi.stubGlobal("getComputedStyle", (node: HTMLElement) => ({ ...style(node),
      backgroundColor: "rgba(0, 0, 0, 0)", backgroundImage: "none", boxShadow: "none",
      borderTopStyle: "none", borderBottomStyle: "none" }));
    try {
      for (let i = 0; i < 12; i++) {
        host.children = [new Node(i % 2 ? "members" : "thread", f.context.box, f.nodes)];
        doc.listeners.get("pointerdown")!({ target: button } as unknown as Event);
        f.open();
        const reveal = body.animations.at(-1) ?? f.context.animations.at(-1);
        expect(reveal).toBeDefined();
        // A route change can retire the body while the stable host is reused.
        reveal!.cancel();
        expect(new Matrix(host.transform).d).toBe(1);
        expect(new Matrix(host.transform).a).toBe(1);
        f.controller.onDockLayout(f.context as unknown as HTMLElement, false);
      }
    } finally { stop(); }
  });
  it("moves a panel as one layer across thread and member swaps", () => {
    const f=fixture();
    const host=new Node("context-content",f.context.box,f.nodes);
    host.dataset.morphContent="";
    f.context.children=[host];
    for (const panel of ["thread","members","thread"]) {
      host.children=[new Node(panel+"-header",{...host.box,height:48},f.nodes),
        new Node(panel+"-body",{...host.box,top:172,height:652},f.nodes)];
      const layers=contentLayers(f.context as unknown as HTMLElement);
      expect(layers).toHaveLength(1);
      expect(layers[0].node === (host as unknown as HTMLElement)).toBe(true);
    }
  });
  it("cannot retire a finished run before releasing its transforms and pinned styles",async()=>{
    const f=fixture();f.open();tick();tick();
    const animations=[...f.stage.animations,...f.context.animations];
    animations.forEach(handle=>handle.finish());
    await drain();
    // A panel swap publishes between animation.finished and the release frame.
    mutations[0].callback([{target:f.context,type:"childList"}]);
    tick();
    for (const handle of animations) expect(handle.cancel).toHaveBeenCalledTimes(1);
    expect(f.stage.style).not.toHaveProperty("overflow","clip");
    expect(f.root.dataset.contextMotion).toBeUndefined();
  });
  it("unobserves repeatedly retired dock and stage nodes while preserving root/current targets, then releases all on disposal", () => {
    const f=fixture();f.controller.reduced=true;f.open();
    const observer=observers[0];
    const dockSelector='[data-scope="shell"][data-part="context"] > [data-scope="sheet"][data-part="content"]';
    let previous=f.context;
    for(let i=0;i<3;i++){
      const next=new Node("context",{...f.context.box},f.nodes);
      f.nodes.set(dockSelector,next);f.controller.onDockLayout(next as unknown as HTMLElement,true);
      expect(observer.observed.has(previous as unknown as Element)).toBe(false);
      expect(observer.unobserved.includes(previous as unknown as Element)).toBe(true);
      expect(observer.observed.has(next as unknown as Element)).toBe(true);
      expect(observer.observed.has(f.root as unknown as Element)).toBe(true);
      previous=next;
    }
    f.nodes.delete(dockSelector);previous.isConnected=false;
    const stage=new Node("stage",{...f.stage.box},f.nodes);
    f.nodes.set('[data-scope="shell"][data-part="stage"]',stage);
    f.controller.update(f.root as unknown as HTMLElement,"none",false,false);
    tick();
    expect(observer.unobserved.includes(previous as unknown as Element)).toBe(true);
    expect(observer.unobserved.includes(f.stage as unknown as Element)).toBe(true);
    expect(observer.unobserved.includes(f.root as unknown as Element)).toBe(false);
    expect(observer.observed.size).toBe(2);
    expect(observer.observed.has(f.root as unknown as Element)).toBe(true);
    expect(observer.observed.has(stage as unknown as Element)).toBe(true);
    f.controller.dispose();expect(observer.observed.size).toBe(0);
  });
  it("animates the real absent ContextSlot none→docked path and preserves the cohort through parent layout and no-op root publications", () => {
    const f=fixture("none");
    f.open();
    f.controller.update(f.root as unknown as HTMLElement,"docked",true,false);
    mutations[0].callback([{target:document.documentElement as unknown as Node,type:"attributes"}]);
    expect(f.root.dataset.contextMotion).toBe("busy");
    tick();tick();
    expect(f.stage.animations.at(-1)?.playState).toBe("running");
    expect(f.context.animations.at(-1)?.playState).toBe("running");
    expect(f.header.animations).toHaveLength(0); // Header is inside the stage, not a second moving surface.
    f.controller.dispose();
  });
  it("takes no first frame from boxes recorded at another window size (window enlarged under an overlay panel)",()=>{
    const f=fixture("overlay");
    // The overlay holds the portal, so the resize's record is skipped and the cache stays small.
    portalStore.setState({phase:"open"} as never);
    f.root.box.width=1600;f.stage.box.width=1000;
    (window.addEventListener as unknown as ReturnType<typeof vi.fn>).mock.calls.find(([name])=>name==="resize")?.[1]();
    portalStore.setState({phase:"idle"});
    f.open();
    expect(f.root.dataset.contextMotion).toBeUndefined();
    expect(f.stage.animations).toHaveLength(0);
    expect(f.context.animations).toHaveLength(0);
    f.controller.dispose();
  });
  it("judges a recorded root box stale only when the window size changed",()=>{
    const box={left:0,top:0,width:1200,height:900};
    expect(dockMeasureStale(null,box)).toBe(true);
    expect(dockMeasureStale(box,{...box})).toBe(false);
    expect(dockMeasureStale(box,{...box,width:1201})).toBe(false);
    expect(dockMeasureStale(box,{...box,width:1600})).toBe(true);
    expect(dockMeasureStale(box,{...box,height:600})).toBe(true);
  });
  it("reads the minifier's seconds token as milliseconds, so the panel still animates", () => {
    const f=fixture();
    const base=getComputedStyle;
    vi.stubGlobal("getComputedStyle",(node:unknown)=>{
      const style=base(node as Element);
      return {...style,getPropertyValue:(name:string)=>
        name==="--hub-motion-utility"?".26s":name==="--hub-motion-control"?".16s":style.getPropertyValue(name)};
    });
    f.open();
    expect(f.context.animations.at(-1)?.options.duration).toBe(260);
    expect(f.stage.animations.at(-1)?.options.duration).toBe(260);
    f.controller.dispose();
  });
  it("retains owned exit handles when removing the ContextSlot changes docked→none", () => {
    const f=fixture("none");f.open();tick();tick();
    f.stage.box.width=1000;f.header.box.width=1000;
    f.controller.mode="none";
    f.controller.onDockLayout(f.context as unknown as HTMLElement,false);
    f.controller.update(f.root as unknown as HTMLElement,"none",false,false);
    expect(f.root.dataset.contextMotion).toBe("busy");
    expect(f.controller.ownedExit()).toHaveLength(1);
    tick();tick();
    expect(f.stage.animations.at(-1)?.playState).toBe("running");
    expect(f.context.animations.at(-1)?.playState).toBe("running");
    expect(f.context.animations.at(-1)?.frames.at(-1)?.opacity).toBe(0);
    f.controller.dispose();
  });
  it("defers an appearance change's measurement past the dock run it cancels", () => {
    const f=fixture("none");f.open();tick();tick();
    const reads=()=>f.stage.reads+f.header.reads+f.context.reads+f.root.reads;
    const before=reads();
    expect(f.root.dataset.contextMotion).toBe("busy");
    f.controller.appearanceChanged();
    expect(f.root.dataset.contextMotion).toBeUndefined();
    expect(reads()).toBe(before);
    tick();tick();
    expect(reads()).toBeGreaterThan(before);
    f.controller.dispose();
  });
  it("takes the switched look's identity without snapping the dock run it was playing", () => {
    const f=fixture("none");f.open();tick();tick();
    const appearance=appliedAppearanceStore.getState();
    const snap=vi.spyOn(f.controller,"snap");
    const html=document.documentElement as unknown as Node;
    switchStatusStore.setState({phase:"animating"});
    appliedAppearanceStore.setState({effective:{...appearance.effective,look:"night-dark"}});
    mutations[0].callback([{target:html,type:"attributes"}]);
    expect(f.root.dataset.contextMotion).toBe("busy");
    expect(snap).not.toHaveBeenCalled();
    switchStatusStore.setState({phase:"idle"});
    mutations[0].callback([{target:html,type:"attributes"}]);
    expect(snap).not.toHaveBeenCalled();
    expect(f.root.dataset.contextMotion).toBe("busy");
    appliedAppearanceStore.setState(appearance);
    f.controller.dispose();
  });
  it("cancels the dock run when the browser zoom changes during a switch", () => {
    const f=fixture("none");f.open();tick();tick();
    const html=document.documentElement as unknown as Node;
    switchStatusStore.setState({phase:"animating"});
    html.zoom="1.25";
    mutations[0].callback([{target:html,type:"attributes"}]);
    expect(f.root.dataset.contextMotion).toBe("busy");
    switchStatusStore.setState({phase:"idle"});
    expect(f.root.dataset.contextMotion).toBeUndefined();
    expect(f.stage.animations[0].cancel).toHaveBeenCalledTimes(1);
    expect(f.context.animations[0].cancel).toHaveBeenCalledTimes(1);
    f.controller.dispose();
  });
  it("cancels on a real document zoom change while no-op appearance publication preserves native motion", () => {
    const f=fixture("none");f.open();tick();tick();
    const html=document.documentElement as unknown as Node;
    html.zoom="1.25";
    mutations[0].callback([{target:html,type:"attributes"}]);
    expect(f.root.dataset.contextMotion).toBeUndefined();
    expect(f.stage.animations[0].cancel).toHaveBeenCalledTimes(1);
    expect(f.context.animations[0].cancel).toHaveBeenCalledTimes(1);
    f.controller.dispose();
  });
  it("holds pane endpoint beyond two frames until actual native geometry publishes",async()=>{
    const f=fixture();
    const slot=new Node("slot",{left:0,top:0,width:1200,height:900},f.nodes);
    const pane=new Node("glass",{left:100,top:124,width:1000,height:700},f.nodes);
    f.nodes.set('[data-scope="world"][data-part="slot"][data-world-slot="front"]',slot);
    f.nodes.set('[data-scope="horizon-world"][data-part="glass"][data-pane="stage"]',pane);
    f.open();tick();tick();
    const held=pane.animations[0];
    [...f.stage.animations,...f.header.animations,...f.context.animations,pane.animations[0]].forEach((a)=>a.finish());
    await drain();tick();tick();tick();tick();
    expect(held.cancel).not.toHaveBeenCalled();
    expect(f.root.dataset.contextMotion).toBe("busy");
    expect(dockPanePublished(pane.style,{left:100,top:124,width:700,height:700},f.root.box)).toBe(false);
    pane.style.width="700px";
    mutations[0].callback([{target:pane,type:"attributes"}]);
    expect(held.cancel).toHaveBeenCalledTimes(1);
    expect(f.root.dataset.contextMotion).toBeUndefined();
    f.controller.dispose();
  });
  it("projects inverse and exit bounds in root zoom coordinates",()=>{
    expect(dockFlip({left:10,top:20,width:200,height:100},{left:20,top:30,width:100,height:100},2)).toBe("translate(-5px, -5px) scale(2, 1)");
    expect(dockExitStyle({left:100,top:248,width:580,height:1400},{left:0,top:0,width:2400,height:1800},2))
      .toEqual({position:"absolute",left:50,top:124,width:290,height:700});
  });
  it("expected grid RO does not cancel its own motion; mid handles stay active without frame reads",()=>{
    const f=fixture();f.open();
    observers[0].callback([{target:f.stage as unknown as Element,contentRect:{width:700}}]);
    expect(f.root.dataset.contextMotion).toBe("busy");
    tick();tick();
    expect(f.stage.animations.at(-1)?.playState).toBe("running");
    expect(f.context.animations.at(-1)?.playState).toBe("running");
    expect(f.context.animations.at(-1)?.frames[0].transform).toBe("translateX(300px)");
    const reads=f.stage.reads+f.header.reads+f.context.reads;
    tick();tick();
    expect(f.stage.reads+f.header.reads+f.context.reads).toBe(reads);
    expect(f.controller.ownedExit()).toHaveLength(1);
    f.controller.dispose();
  });
  it("open→close reversal starts from current presentation and stale completion cannot end the new run",async()=>{
    const f=fixture();f.open();tick();tick();
    const old=[...f.stage.animations,...f.header.animations,...f.context.animations];
    f.stage.transform="matrix(1.2,0,0,1,0,0)";f.context.opacity="0.4";
    f.stage.box.width=1000;f.header.box.width=1000;
    f.controller.onDockLayout(f.context as unknown as HTMLElement,false);
    expect(f.stage.animations.at(-1)?.frames[0].transform).toBe("translate(0px, 0px) scale(0.84, 1)");
    expect(f.context.animations.at(-1)?.frames[0].opacity).toBe(0.4);
    old.forEach((handle)=>handle.finish());await drain();
    expect(f.root.dataset.contextMotion).toBe("busy");
    tick();tick();
    expect(f.context.animations.at(-1)?.playState).toBe("running");
    f.controller.dispose();
  });
  it("holds a closing panel at its exit frame until the retained sheet unmounts, so it never flashes back",async()=>{
    const f=fixture();f.open();tick();tick();
    f.stage.box.width=1000;f.header.box.width=1000;
    f.controller.onDockLayout(f.context as unknown as HTMLElement,false);
    tick();tick();
    const exit=f.context.animations.at(-1)!;
    [...f.stage.animations,...f.header.animations,...f.context.animations].forEach((handle)=>handle.finish());
    await drain();tick();
    expect(exit.cancel).not.toHaveBeenCalled();
    expect(f.root.dataset.contextMotion).toBe("busy");
    f.controller.attachDock(null);tick();
    expect(exit.cancel).toHaveBeenCalledTimes(1);
    expect(f.root.dataset.contextMotion).toBeUndefined();
    f.controller.dispose();
  });
  it("reduced motion takes the target immediately on the panel's open and close and never marks bounds busy",()=>{
    const f=fixture();f.controller.update(f.root as unknown as HTMLElement,"docked",false,true);f.open();
    expect(f.stage.animations).toHaveLength(0);expect(f.context.animations).toHaveLength(0);
    expect(f.root.dataset.contextMotion).toBeUndefined();
    f.stage.box.width=1000;f.header.box.width=1000;f.controller.mode="docked";
    f.controller.onDockLayout(f.context as unknown as HTMLElement,false);
    f.controller.update(f.root as unknown as HTMLElement,"docked",false,true);
    expect(f.stage.animations).toHaveLength(0);expect(f.context.animations).toHaveLength(0);
    expect(f.root.dataset.contextMotion).toBeUndefined();f.controller.dispose();
  });
  it("real root resize and dock→overlay cancel only owned handles and release the busy marker",()=>{
    const f=fixture();f.open();tick();tick();
    observers[0].callback([{target:f.root as unknown as Element,contentRect:{width:900}}]);
    expect(f.root.dataset.contextMotion).toBeUndefined();
    expect(f.stage.animations[0].cancel).toHaveBeenCalled();
    f.controller.update(f.root as unknown as HTMLElement,"overlay",false,false);
    expect(f.controller.ownedExit()).toHaveLength(0);f.controller.dispose();
  });
});

describe("End-anchored stage content",()=>{
  const stage={left:304,top:72,width:854,height:816};
  it("rides the end edge for a header's tools and a composer's buttons, not for the title or full-width content",()=>{
    expect(endAnchored({left:798,top:85,width:348,height:34},stage)).toBe(true);
    expect(endAnchored({left:1092,top:822,width:36,height:36},stage)).toBe(true);
    expect(endAnchored({left:324,top:83,width:281,height:37},stage)).toBe(false);
    expect(endAnchored({left:304,top:132,width:854,height:756},stage)).toBe(false);
    // Centred content holds its place.
    expect(endAnchored({left:631,top:400,width:200,height:80},stage)).toBe(false);
  });
});
