// The docked context column's motion, in every look (design-system 5.2, M2): the column opens out
// of the button that opened it -- its frame moves and scales from the button's box while its
// content keeps its own size inside it -- as the stage's frame eases to its new width (a FLIP whose
// content holds its new layout and whose end-anchored tools ride its moving edge), so no text ever
// stretches and no header tool blinks. It closes back into the newest
// stage-header button the reader pressed as the stage's frame widens again. Without
// such a button (a shortcut) the column slides from the stage's edge. Compositor-only (transform
// and opacity, sampled along the look's curve), timed by the look's tokens; reduced motion takes
// the target at once. Horizon's world draws the column's and the stage's glass as panes of its
// own: those follow the same run.
import {useCallback, useLayoutEffect, useMemo, useRef, type CSSProperties, type RefObject} from "react";
import {useStore} from "zustand";
import {appliedAppearanceStore} from "../../shared/theme/applyAppearance";
import {switchStatusStore} from "../../shared/theme/experienceSwitch";
import {hubRevealAnimation} from "../../shared/ui/motion/motionConfig";
import {contentLayers, paintsSurface} from "../../shared/ui/motion/contentLayers";
import {boxFlip, bottomAnchored, easingCurve, endAnchored, morphOpacity, recentPress} from "../../shared/ui/motion/morphOrigin";
import {curveKeyframes, sampleCurve} from "../../shared/ui/motion/sampleCurve";
import {useHubMotion} from "../../shared/ui/motion/useHubMotion";
import {tokenTime, useOverlayPresence, type OverlayExitAnimation} from "../../shared/ui/overlay/useHubFloating";
import {portalStore} from "../../shared/ui/portal/portalStore";
import {type DockMotion} from "./dockMotionContext";
import {useContextColumn} from "./RegionSlots";

export interface DockBox {left:number; top:number; width:number; height:number}
export {endAnchored};
export function dockFlip(first: DockBox, last: DockBox, zoom = 1): string {
  return `translate(${(first.left-last.left)/zoom}px, ${(first.top-last.top)/zoom}px) scale(${last.width > 0 ? first.width/last.width : 1}, ${last.height > 0 ? first.height/last.height : 1})`;
}
export function dockExitStyle(box: DockBox | null, root: DockBox | null, zoom = 1): CSSProperties | undefined {
  if (box === null || root === null) return undefined;
  return {position:"absolute", left:(box.left-root.left)/zoom, top:(box.top-root.top)/zoom, width:box.width/zoom, height:box.height/zoom};
}
/**
 * Whether the boxes the controller recorded (`recorded`, the shell root's) predate a resize of the
 * window: a FLIP built from them mixes a small window's boxes and zoom with the large one's, and
 * the counter transforms of the column's content (1 / the frame's scale) blow its avatars and text
 * up. `record` is skipped while an overlay holds the portal, so a window enlarged under an open
 * overlay panel leaves the cache at the small window until the next frame.
 */
export function dockMeasureStale(recorded: DockBox | null, current: DockBox): boolean {
  return recorded === null || Math.abs(recorded.width - current.width) > 2 || Math.abs(recorded.height - current.height) > 2;
}
/** Where a running morph is (one sample of its progress, at a reversal), or null. */
function morphProgress(morph:{animation:Animation; values:number[]} | undefined): number | null {
  if (morph === undefined) return null;
  const duration = Number(morph.animation.effect?.getTiming().duration);
  const time = Number(morph.animation.currentTime ?? 0);
  if (!Number.isFinite(duration) || duration <= 0 || morph.values.length === 0) return null;
  const index = Math.round(Math.min(1, Math.max(0, time/duration))*(morph.values.length-1));
  return morph.values[index] ?? null;
}

/** Match actual publisher CSS geometry, not the transform-held visual rectangle. */
export function dockPanePublished(style: Pick<CSSStyleDeclaration,"left"|"top"|"width"|"height">, box:DockBox, root:DockBox, zoom=1): boolean {
  return [[style.left,(box.left-root.left)/zoom],[style.top,(box.top-root.top)/zoom],
    [style.width,box.width/zoom],[style.height,box.height/zoom]].every(([value,expected]) =>
    Number.isFinite(parseFloat(String(value))) && Math.abs(parseFloat(String(value))-Number(expected)) < 2);
}
type Target = {node:HTMLElement; box:DockBox; opacity?:number};
type Run = {open:boolean; generation:number; root:HTMLElement; rootBox:DockBox; first:Map<string,Target>; last:Map<string,Target>; animations:Animation[]; panes:Map<HTMLElement,{animation:Animation; box:DockBox}>; zoom:number; duration:number; easing:string; frame:number; playing:boolean; mainFinished:boolean; contextOpacity:number; contextTarget:DockBox | null; restore:(() => void)[]; morph?:{animation:Animation; values:number[]}};
const rect = (node:HTMLElement): DockBox => {
  const box = node.getBoundingClientRect();
  return {left:box.left, top:box.top, width:box.width, height:box.height};
};
const roots = new WeakMap<HTMLElement, ContextDockController>();
const revealShift = hubRevealAnimation(false).initial.y ?? 0;
const stageSelector = '[data-scope="shell"][data-part="stage"]';
const dockSelector = '[data-scope="shell"][data-part="context"] > [data-scope="sheet"][data-part="content"]';
const stageHeaderSelector = '[data-scope="shell"][data-part="stage-header"]';

/** Owns only transient transform/opacity handles and inline styles; world pixels/maps remain their existing owner's. */
export class ContextDockController {
  dock:HTMLElement | null = null;
  reduced = false;
  mode = "none";
  private goal:boolean | null = null;
  private root:HTMLElement | null = null;
  private cache = new Map<string,Target>();
  private rootBox:DockBox | null = null;
  /** The padding box the exiting column's region is placed in (its containing block). */
  private exitBox:DockBox | null = null;
  private zoom = 1;
  private run:Run | null = null;
  private generation = 0;
  private resize:ResizeObserver | null = null;
  private mutation:MutationObserver | null = null;
  private releasePortal:(() => void) | null = null;
  private releaseSwitch:(() => void) | null = null;
  private switching = false;
  /** The root and document zoom when the switch began, compared again at settle. */
  private switchZoom = "";
  private opener:HTMLElement | null = null;
  private focusInside = false;
  private recordFrame = 0;
  private identity = "";

  private layoutSnapshot(): {identity:string, zoom:string} {
    const {effective} = appliedAppearanceStore.getState();
    const rootZoom = this.root === null ? "" : getComputedStyle(this.root).zoom;
    const documentZoom = getComputedStyle(document.documentElement).zoom;
    return {
      identity: `${effective.look}:${effective.material}:${effective.density}:${effective.dpr}:${rootZoom}:${documentZoom}`,
      zoom: `${rootZoom}:${documentZoom}`,
    };
  }
  private layoutIdentity(): string { return this.layoutSnapshot().identity; }

  private dockAnimations(): Animation[] {
    const dock = this.dock;
    return this.run?.animations.filter((animation) => {
      const target = animation.effect instanceof KeyframeEffect ? animation.effect.target : null;
      return target !== null && dock !== null && (target === dock || dock.contains(target));
    }) ?? [];
  }
  /**
   * The exit the retained dock waits for. The shell's leaf asks in the frame after the commit that
   * closed the column, when the column's own effect has started the exit; with no exit yet, it
   * waits a microtask and then for the exit started by then, if any.
   */
  readonly ownedExit = (): OverlayExitAnimation[] => {
    const owned = this.dockAnimations();
    if (owned.length > 0 || this.mode === "overlay" || this.reduced) return owned;
    return [{finished:new Promise<void>((resolve) => queueMicrotask(() => {
      void Promise.allSettled(this.dockAnimations().map((animation) => animation.finished)).then(() => resolve());
    }))}];
  };
  readonly attachDock = (node:HTMLElement | null): void => { this.dock = node; };
  readonly onDockLayout = (node:HTMLElement, open:boolean): void => {
    const root = node.closest<HTMLElement>('[data-scope="shell"][data-part="root"]');
    if (root === null) return;
    this.bind(root);
    this.dock = node;
    if (this.goal === null || this.goal === open) {
      this.goal = open;
      if (this.run === null) this.record();
      return;
    }
    this.begin(open);
  };
  readonly exitStyle = (): CSSProperties | undefined => dockExitStyle(this.run?.last.get("context")?.box ?? this.cache.get("context")?.box ?? null, this.exitBox ?? this.rootBox, this.zoom);

  update(root:HTMLElement | null, mode:string, shown:boolean, reduced:boolean): void {
    this.mode = mode;
    this.reduced = reduced;
    if (root !== null) this.bind(root);
    // A removed ContextSlot closes through the retained dock's child layout effect.
    // Overlay reparenting and reduced motion cannot retain a dock animation.
    if (mode === "overlay" || reduced) this.snap();
    if (this.goal === null || mode === "overlay") this.goal = mode === "docked" && shown;
    // The shell's leaf runs this layout effect before the column's own in the same commit: a
    // measure now would take the new layout as the coming run's first frame, so it waits a frame.
    if (this.run === null) this.scheduleRecord();
  }
  private bind(root:HTMLElement): void {
    if (this.root === root) return;
    this.dispose();
    this.cache.clear();
    this.rootBox = null;
    this.goal = null;
    this.opener = null;
    this.focusInside = false;
    this.root = root;
    this.switching = switchStatusStore.getState().phase !== "idle";
    const layout = this.layoutSnapshot();
    this.identity = layout.identity;
    this.switchZoom = this.switching ? layout.zoom : "";
    roots.set(root, this);
    this.resize = new ResizeObserver((entries) => {
      // Expected grid size change belongs to this FLIP. A real root resize cancels it.
      if (this.run !== null && entries.some((entry) => entry.target === root &&
        Math.abs(entry.contentRect.width-(this.rootBox?.width ?? 0)/this.zoom) > 2)) this.snap();
      if (this.run === null) this.record();
    });
    this.resize.observe(root);
    const stage = root.querySelector<HTMLElement>(stageSelector);
    if (stage !== null) this.resize.observe(stage);
    this.mutation = new MutationObserver((changes) => {
      if (changes.some((change) => change.target === document.documentElement || change.target === root)) {
        // A look switch is relayouting every token: probing computed zoom here
        // costs the switch's capture. A browser zoom also fires `resize`, whose
        // handler snaps and records, and the settle subscriber compares zoom
        // again, so the probe can wait for the switch to end.
        if (switchStatusStore.getState().phase === "idle") {
          const identity = this.layoutIdentity();
          if (identity !== this.identity) {
            this.identity = identity;
            this.snap(false); this.scheduleRecord();
          }
        }
        if (changes.every((change) => change.target === document.documentElement)) return;
      }
      if (this.run !== null) {
        this.published();
      } else if (changes.some((change) => change.target === root ||
        (change.type === "childList" && change.target instanceof Element && change.target.matches('[data-scope="shell"][data-part="layout"],[data-scope="shell"][data-part="context"]')) ||
        (change.target instanceof Element && change.target.matches(`${stageSelector},${dockSelector}`)))) this.scheduleRecord();
    });
    this.mutation.observe(root, {subtree:true, childList:true, attributes:true, attributeFilter:["style", "hidden"]});
    this.mutation.observe(document.documentElement, {attributes:true, attributeFilter:["style", "class"]});
    root.addEventListener("focusin", this.onFocus);
    root.addEventListener("pointerdown", this.onPointer);
    window.addEventListener("resize", this.onResize);
    this.releasePortal = portalStore.subscribe((state) => {
      if (state.phase !== "idle") this.snap(false);
      else this.scheduleRecord();
    });
    // The switch's new class is the new layout identity. Take it once the switch has settled, so
    // the first later class change (a theme token, a zoom) does not mistake it for a new layout
    // and snap a dock run that is still playing. A zoom change during the switch is different:
    // every box moved, so cancel the run instead of absorbing the new zoom into that identity.
    this.releaseSwitch = switchStatusStore.subscribe((state) => {
      if (state.phase !== "idle") {
        if (!this.switching) this.switchZoom = this.layoutSnapshot().zoom;
        this.switching = true;
        return;
      }
      if (!this.switching) return;
      this.switching = false;
      const layout = this.layoutSnapshot();
      this.identity = layout.identity;
      if (layout.zoom !== this.switchZoom) { this.snap(false); this.scheduleRecord(); }
      this.switchZoom = "";
    });
  }
  private onFocus = (event:FocusEvent) => { this.focusInside = this.dock?.contains(event.target as Node) ?? false; };
  private onPointer = (event:PointerEvent) => {
    if ((event.target as Element).closest('[data-scope="sheet"][data-part="resize-handle"]') !== null) this.snap();
  };
  private onResize = () => { this.snap(); this.record(); };
  /**
   * A look/material/density change applies every token and relayouts the whole
   * document. Cancel a dock run now, as `snap()` does, but read the dock's new
   * boxes on the next frame: measuring synchronously inside the appearance
   * commit adds a forced layout to the experience switch's capture, before its
   * crossfade can start.
   */
  appearanceChanged(): void {
    this.snap(false);
    this.scheduleRecord();
  }
  private scheduleRecord(): void {
    if (this.recordFrame !== 0) return;
    this.recordFrame = requestAnimationFrame(() => { this.recordFrame = 0; if (this.run === null) this.record(); });
  }
  private targets(): Map<string,Target> {
    const found = new Map<string,Target>();
    if (this.root === null) return found;
    for (const [key, selector] of [["stage",stageSelector], ["context",dockSelector]]) {
      const node = this.root.querySelector<HTMLElement>(selector);
      if (node !== null && node.isConnected) found.set(key,{node,box:rect(node)});
    }
    return found;
  }
  private record(): void {
    if (this.root === null || this.run !== null || portalStore.getState().phase !== "idle") return;
    this.rootBox = rect(this.root);
    this.zoom = this.root.offsetWidth > 0 ? this.rootBox.width/this.root.offsetWidth : 1;
    const next = this.targets();
    const nodes = new Set([...next.values()].map((target) => target.node));
    for (const target of this.cache.values()) {
      if (target.node !== this.root && !nodes.has(target.node)) this.resize?.unobserve(target.node);
    }
    this.cache = next;
    for (const target of this.cache.values()) this.resize?.observe(target.node);
    // A look's frame may position the column's region (Aperture's sheet): the exit places it there.
    const container = next.get("context")?.node.parentElement?.offsetParent;
    if (container instanceof HTMLElement) {
      const box = rect(container);
      this.exitBox = {...box, left:box.left+container.clientLeft*this.zoom, top:box.top+container.clientTop*this.zoom};
    }
  }
  private presentation(): Map<string,Target> {
    if (this.run === null) return new Map(this.cache);
    // One reversal sample, projected onto the previous logical box; no animation frame reads.
    const found = new Map<string,Target>();
    for (const [key,target] of this.run.last) {
      const matrix = new DOMMatrixReadOnly(getComputedStyle(target.node).transform);
      found.set(key,{node:target.node,opacity:parseFloat(getComputedStyle(target.node).opacity),box:{left:target.box.left+matrix.e*this.run.zoom, top:target.box.top+matrix.f*this.run.zoom,
        width:target.box.width*matrix.a, height:target.box.height*matrix.d}});
    }
    return found;
  }
  private begin(open:boolean): void {
    const root = this.root;
    if (root === null || this.dock === null) return;
    // The cache and zoom were taken at another window size (an overlay panel held the portal
    // while the window resized, then docked): there is no first frame to grow from. Take the
    // present layout, and animate from the next open or close.
    if (this.run === null && dockMeasureStale(this.rootBox, rect(root))) {
      this.goal = open;
      this.record();
      this.scheduleRecord();
      return;
    }
    const first = this.presentation();
    // A reversal's morph continues from where it is: its progress, one sample.
    const morphAt = morphProgress(this.run?.morph);
    this.snap(false);
    this.goal = open;
    if (open && document.activeElement instanceof HTMLElement && !this.dock.contains(document.activeElement)) this.opener = document.activeElement;
    if (!open && this.focusInside && (document.activeElement === document.body || this.dock.contains(document.activeElement))) {
      if (this.opener?.isConnected && this.opener.closest("[inert]") === null) this.opener.focus({preventScroll:true});
    }
    const style = getComputedStyle(root);
    // The token helper reads both `260ms` and the minifier's `.26s`; `parseFloat` alone read the
    // shipped seconds spelling as fractions of a millisecond, so the column appeared at once.
    const duration = this.reduced ? 0 : tokenTime(root, open ? "--hub-motion-utility" : "--hub-motion-control");
    if (!Number.isFinite(duration) || duration <= 0 || this.mode === "overlay" || (open && this.mode !== "docked") || portalStore.getState().phase !== "idle") {
      this.record();
      return;
    }
    const last = this.targets();
    const run:Run = {open, generation:++this.generation, root, rootBox:this.rootBox ?? rect(root), first, last, animations:[], panes:new Map(), zoom:this.zoom,
      duration, easing:style.getPropertyValue("--hub-ease-standard").trim() || "linear", frame:0, playing:false, mainFinished:false,
      contextOpacity:first.get("context")?.opacity ?? (open ? 0 : 1), contextTarget:null, restore:[]};
    this.run = run;
    root.dataset.contextMotion = "busy";
    const stage = last.get("stage");
    const priorStage = first.get("stage");
    // The stage's content that rides its end edge, and how far that edge starts from its place.
    const riders:HTMLElement[] = [];
    let endShift = 0;
    if (stage !== undefined && priorStage !== undefined) {
      // The stage's box eases to its new width (a FLIP). What paints its frame (a look's card, its
      // header bar, the composer's pill) stretches with it; the content inside holds its new
      // layout against it, so no text stretches: only the frame's edges move, and a stage that
      // widens shows its new edge's content as the frame reaches it, never under the column.
      // Content anchored to the end edge (the stage header's tools) rides that edge instead: it
      // never waits outside a widening frame nor stands in the column's place as it narrows, so
      // no header tool blinks out and back while the column opens or closes.
      const flip = boxFlip(priorStage.box,stage.box,run.zoom);
      const progress = sampleCurve(easingCurve(run.easing));
      const width = stage.box.width/run.zoom;
      // Measured before the frame takes its first transform, which would scale every box in it.
      const layers = contentLayers(stage.node);
      // The frame is what shows: content laid out wider than it waits outside it.
      this.pin(run,stage.node,"overflow","clip");
      this.animate(run,stage.node,curveKeyframes(progress,(value) => ({transform:flip.frame(value)})));
      for (const {node:child, box} of layers) {
        const offset = {x:(box.left-stage.box.left)/run.zoom, y:(box.top-stage.box.top)/run.zoom};
        const ride = endAnchored(box,stage.box);
        if (ride) riders.push(child);
        this.animate(run,child,curveKeyframes(progress,(value) => ({transform:ride ? flip.ride(value,offset,width) : flip.hold(value,offset)})));
      }
      endShift = priorStage.box.left+priorStage.box.width-(stage.box.left+stage.box.width);
    }
    const context = last.get("context");
    if (context !== undefined) {
      const prior = first.get("context");
      const control = this.control(open);
      if (control !== null) {
        // Out of the button, or back into it: a frame grows from (shrinks into) the button's box
        // and the content keeps its size inside it, clipped by it. A column that paints its own
        // surface grows whole; one whose surface a look paints under it (Horizon's glass pane,
        // Aperture's sheet) keeps that surface in place, where it fades, and grows its content.
        const painted = paintsSurface(getComputedStyle(context.node));
        const body = context.node.querySelector<HTMLElement>(':scope > [data-scope="sheet"][data-part="body"]');
        const frameNode = painted || body === null ? context.node : body;
        const frameBox = frameNode === context.node ? context.box : rect(frameNode);
        // The button's box is read with the stage's first transforms on: where it is as the run
        // starts. Closing into a button that rides the stage's end edge, the column shrinks into
        // where that edge brings it at the end instead.
        const controlBox = rect(control as HTMLElement);
        const ridden = !open && riders.some((rider) => rider.contains(control));
        const flip = boxFlip(ridden ? {...controlBox,left:controlBox.left-endShift} : controlBox,frameBox,run.zoom);
        const from = morphAt ?? (open ? 0 : 1);
        const values = sampleCurve(easingCurve(run.easing)).map((value) => open ? from+(1-from)*value : from*(1-value));
        // Take offsets in the final layout, before the paused first frame scales the sheet.
        const layers = contentLayers(frameNode);
        this.pin(run,frameNode,"overflow","hidden");
        // The content leaves the column's box on its way to the button.
        if (frameNode !== context.node) this.pin(run,context.node,"overflow","visible");
        const frame = this.animate(run,frameNode,curveKeyframes(values,(value) => ({transform:flip.frame(value),opacity:morphOpacity(value)})));
        run.morph = {animation:frame,values};
        for (const {node:child, box} of layers) {
          const offset = {x:(box.left-frameBox.left)/run.zoom, y:(box.top-frameBox.top)/run.zoom};
          const x = endAnchored(box,frameBox) ? "end" : "start";
          const y = bottomAnchored(box,frameBox) ? "end" : "start";
          this.animate(run,child,curveKeyframes(values,(value) => ({transform:flip.edge(value,offset,frameBox.width/run.zoom,frameBox.height/run.zoom,x,y)})));
        }
        run.contextTarget = open || !painted ? context.box : rect(control as HTMLElement);
        if (open && painted) this.back(context.node,run);
      } else {
        const firstStage = first.get("stage")?.box;
        const lastStage = last.get("stage")?.box;
        const gap = lastStage === undefined ? 0 : context.box.left-(lastStage.left+lastStage.width);
        const enterX = firstStage === undefined ? revealShift : (firstStage.left+firstStage.width+gap-context.box.left)/run.zoom;
        const priorGap = prior === undefined || firstStage === undefined ? gap : prior.box.left-(firstStage.left+firstStage.width);
        const exitX = lastStage === undefined ? revealShift : (lastStage.left+lastStage.width+priorGap-context.box.left)/run.zoom;
        run.contextTarget = open ? context.box : {...context.box,left:context.box.left+exitX*run.zoom};
        const from = prior === undefined ? `translateX(${enterX}px)` : dockFlip(prior.box,context.box,run.zoom);
        this.animate(run,context.node,open ? [{transform:from,opacity:run.contextOpacity},{transform:"none",opacity:1}]
          : [{transform:from,opacity:run.contextOpacity},{transform:`translateX(${exitX}px)`,opacity:0}],run.easing);
      }
    }
    // Existing Horizon observer publishes the paused presentation's pane boxes at the next frame.
    run.frame = requestAnimationFrame(() => { run.frame = requestAnimationFrame(() => this.play(run)); });
  }
  /**
   * Opening, the stage's frame leaves the column's place as the column grows out of its button:
   * a copy of the column's surface fades in behind it there, so the backdrop never shows through
   * (a look whose frame paints that place itself, or whose column has no surface, needs none).
   */
  private back(dock:HTMLElement, run:Run): void {
    const region = dock.parentElement;
    const style = getComputedStyle(dock);
    if (region === null || (style.backgroundColor === "rgba(0, 0, 0, 0)" && style.backgroundImage === "none")) return;
    const backer = document.createElement("div");
    backer.setAttribute("aria-hidden","true");
    backer.dataset.dockBacker = "";
    Object.assign(backer.style,{position:"absolute",inset:"0",pointerEvents:"none",background:style.background,
      backdropFilter:style.backdropFilter,borderRadius:style.borderRadius});
    region.prepend(backer);
    run.restore.push(() => backer.remove());
    const fade = backer.animate([{opacity:0},{opacity:1,offset:0.3},{opacity:1}],{duration:run.duration,easing:"linear",fill:"both"});
    fade.pause();
    run.animations.push(fade);
  }
  /** Sets `node`'s inline `property` for `run`, restored when the run ends. */
  private pin(run:Run, node:HTMLElement, property:"overflow"|"transformOrigin"|"willChange", value:string): void {
    const before = node.style[property];
    node.style[property] = value;
    run.restore.push(() => { node.style[property] = before; });
  }
  /** A paused, sampled (linear) animation of `node` in `run`, about its top-left corner. */
  private animate(run:Run, node:HTMLElement, keyframes:Keyframe[], easing = "linear"): Animation {
    // The origin is a style, never a keyframe: an origin in keyframes keeps it off the compositor.
    this.pin(run,node,"transformOrigin","0 0");
    this.pin(run,node,"willChange","transform, opacity");
    const animation = node.animate(keyframes,{duration:run.duration,easing,fill:"both"});
    animation.pause();
    run.animations.push(animation);
    return animation;
  }
  /**
   * The button the column grows out of (a press outside it within the last second) or closes back
   * into (the newest stage-header press: the header's panel buttons and search open and close it),
   * if it is on screen; else none, and the column slides.
   */
  private control(open:boolean): Element | null {
    const dock = this.dock;
    if (open) return recentPress((element) => dock === null || !dock.contains(element));
    return recentPress((element) => element.closest(stageHeaderSelector) !== null &&
      (dock === null || !dock.contains(element)), Number.POSITIVE_INFINITY);
  }
  private play(run:Run): void {
    if (this.run !== run || roots.get(run.root) !== this || !run.root.isConnected) return;
    run.frame = 0;
    const slot = run.root.querySelector<HTMLElement>('[data-scope="world"][data-part="slot"][data-world-slot="front"]');
    for (const key of ["stage","context"]) {
      const target = run.last.get(key);
      const pane = slot?.querySelector<HTMLElement>(`[data-scope="horizon-world"][data-part="glass"][data-pane="${key}"]`);
      if (target === undefined || pane === null || pane === undefined || pane.hidden) continue;
      const actual = rect(pane);
      if (actual.width === 0 || actual.height === 0) continue;
      const destination = key === "context" ? run.contextTarget ?? target.box : target.box;
      const priorWillChange = pane.style.willChange;
      pane.style.willChange = "transform, opacity";
      run.restore.push(() => { pane.style.willChange = priorWillChange; });
      const animation = pane.animate([{transformOrigin:"0 0",transform:"none",opacity:key === "context" ? run.contextOpacity : 1},
        {transformOrigin:"0 0",transform:dockFlip(destination,actual,run.zoom),opacity:key === "context" && !this.goal ? 0 : 1}],
        {duration:run.duration,easing:run.easing,fill:"both"});
      animation.pause();
      run.panes.set(pane,{animation,box:destination});
    }
    run.playing = true;
    const start = document.timeline.currentTime;
    for (const animation of [...run.animations,...[...run.panes.values()].map((pane) => pane.animation)]) {
      animation.play();
      if (typeof start === "number") animation.startTime = start;
    }
    void Promise.allSettled(run.animations.map((animation) => animation.finished)).then(() => this.finish(run));
  }
  private finish(run:Run): void {
    if (this.run !== run) return;
    // A closing panel's last frame is its invisible box inside the button. Keep that fill until
    // the retained sheet unmounts (its ref detaches) so the full column never flashes back for a
    // frame between the exit and the unmount. An opening panel ends at its natural box, so it can
    // release at once. The cap only matters if a caller never detaches the retained dock.
    let held = 0;
    const release = () => {
      run.frame = 0;
      if (this.run !== run) return;
      if (!run.open && this.dock !== null && this.dock.isConnected && held < 12) {
        held += 1;
        run.frame = requestAnimationFrame(release);
        return;
      }
      for (const animation of run.animations) animation.cancel();
      for (const undo of run.restore.splice(0)) undo();
      // A mutation may publish between finish and this frame. Only now is
      // it safe for published() to retire the run and cancel its frame.
      run.mainFinished = true;
      this.published();
      // One delivery opportunity; later actual style/hidden publications drive the handshake.
      if (this.run === run) run.frame = requestAnimationFrame(() => {run.frame=0;this.published();});
    };
    run.frame = requestAnimationFrame(release);
  }
  private published(): void {
    const run = this.run;
    if (run === null || !run.mainFinished) return;
    for (const [node,pane] of run.panes) {
      // Hidden/detached is a safe unavailable endpoint; otherwise wait for actual full geometry.
      if (!node.isConnected || node.hidden || dockPanePublished(node.style,pane.box,run.rootBox,run.zoom)) {
        pane.animation.cancel();
        run.panes.delete(node);
      }
    }
    if (run.panes.size === 0) {
      cancelAnimationFrame(run.frame);
      this.run = null;
      this.clearBusy(run.root);
      this.record();
    }
  }
  private clearBusy(root:HTMLElement): void {
    if (roots.get(root) === this) delete root.dataset.contextMotion;
  }
  snap(record = true): void {
    const run = this.run;
    this.generation += 1;
    this.run = null;
    if (run !== null) {
      cancelAnimationFrame(run.frame);
      for (const animation of [...run.animations,...[...run.panes.values()].map((pane) => pane.animation)]) animation.cancel();
      for (const undo of run.restore.splice(0)) undo();
      this.clearBusy(run.root);
    }
    if (record) this.record();
  }
  dispose(): void {
    this.snap(false);
    cancelAnimationFrame(this.recordFrame);
    this.recordFrame = 0;
    this.resize?.disconnect();
    this.mutation?.disconnect();
    this.releasePortal?.();
    this.releaseSwitch?.();
    if (this.root !== null) {
      this.root.removeEventListener("focusin",this.onFocus);
      this.root.removeEventListener("pointerdown",this.onPointer);
      this.clearBusy(this.root);
      if (roots.get(this.root) === this) roots.delete(this.root);
    }
    window.removeEventListener("resize",this.onResize);
    this.root = null;
  }
}

/** This optional leaf publishes motion; loading it never replaces the shell or its portals. */
export function ContextDockMotionOwner({root, onMotion}: {
  root:RefObject<HTMLDivElement | null>; onMotion(motion:DockMotion | null):void;
}) {
  const motion = useContextDockMotion(root);
  useLayoutEffect(() => { onMotion(motion); }, [motion,onMotion]);
  useLayoutEffect(() => () => onMotion(null), [onMotion]);
  return null;
}

export function useContextDockMotion(root:RefObject<HTMLDivElement | null>, enabled = true): DockMotion {
  const context = useContextColumn();
  const motion = useHubMotion();
  const appearance = useStore(appliedAppearanceStore, ({effective}) =>
    `${effective.look}:${effective.material}:${effective.density}:${effective.dpr}`);
  const controller = useRef<ContextDockController | null>(null);
  if (controller.current === null) controller.current = new ContextDockController();
  const current = controller.current;
  current.mode = enabled ? context.mode : "none";
  current.reduced = motion.reduced;
  const element = useRef<Element | null>(null);
  const attach = useCallback((node:HTMLElement | null) => { element.current = node; current.attachDock(node); }, [current]);
  const presence = useOverlayPresence(enabled && context.mode === "docked" && context.shown, element, false, current.ownedExit);
  useLayoutEffect(() => {
    if (!enabled) { current.dispose(); return; }
    current.update(root.current?.closest<HTMLElement>('[data-scope="shell"][data-part="root"]') ?? null,
      context.mode,context.shown,motion.reduced);
  }, [current,enabled,context.mode,context.shown,motion.reduced,root]);
  const previousAppearance = useRef(appearance);
  useLayoutEffect(() => {
    if (previousAppearance.current !== appearance) current.appearanceChanged();
    previousAppearance.current = appearance;
  }, [current,appearance]);
  useLayoutEffect(() => () => current.dispose(), [current]);
  return useMemo(() => ({mounted:presence.mounted, attach, layout:current.onDockLayout,
    exitStyle:current.exitStyle}), [presence.mounted,attach,current]);
}
