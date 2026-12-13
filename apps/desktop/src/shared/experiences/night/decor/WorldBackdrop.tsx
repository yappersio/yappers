// Night Transit world (design-system 4.2 Backdrop; the mockup's `#worlds`):
// the current place graded to blue hour, full bleed behind the panels, with
// its drift (48 s), aircraft beacons and light trails as ambient loops
// (5.4), the baked smoked glass under the three panels (T2: a blurred,
// saturated 1/8 copy of the world, drifting with it, clipped to the panels'
// union), and a static vignette and top band.
//
// The two world slots: the front slot shows the place. While a portal runs a
// new place goes to the back slot (the ring flight builds it there itself;
// any other director gets it from here) and the engine swaps the slots at
// Settle, after which the front view is adopted, never rebuilt. Outside a
// portal (a route without one, portals off, a settled resize) the new picture
// is built in the back slot, fades in once it shows, and the slots swap. Only
// the view a swap retired is cleared. Every picture bakes at idle
// (portal/layers.ts); the world is keyed by the settled window size.
//
// `NightPlace` is a place in a box of its own (portholes, the station sign,
// the voice stage, the peek, the hero), cropped to the box and rebuilt only
// once a new box size settles.

import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type RefObject } from "react";
import { useStore } from "zustand";

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { WorldBackdropProps } from "../../../theme/decorSlots";
import type { WorldHandle } from "../../../theme/themePack";
import { ambientMode, registerAmbientLoop, type AmbientMode } from "../../../ui/motion/ambientPolicy";
import { hasSurfaceBox, watchSurfaceLayout } from "../../../ui/portal/surfaceVisibility";
import { portalStore } from "../../../ui/portal/portalStore";
import { textures } from "../../../ui/portal/textureCache";
import { sessionSheetWidth } from "../../../ui/overlay/sheetWidths";
import { windowSizeStore, worldDpr } from "../../../ui/portal/worldBakeQueue";
import { createWorldHandle, retireCanceledSpare } from "../../../ui/portal/worldSlots";
import { framingOf, type FramingUse } from "../art/renderPlace";
import {
  bakePortalAtIdle,
  buildPlace,
  clearPlace,
  placeLoops,
  placeTextureKey,
  placeViewIn,
  placeViewGeneration,
  rootZoom,
  worldFadeAnimation,
  type PlaceRequest,
  type PlaceView,
} from "../portal/layers";

interface LoopModes {
  drift: AmbientMode;
  beacon: AmbientMode;
  transient: AmbientMode;
}

/** The ambient modes of the world's three loop kinds under the appearance settings. */
function useLoopModes(): LoopModes {
  const ambient = useStore(appliedAppearanceStore, (state) => state.effective.ambient);
  const reducedMotion = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const drift = ambientMode("drift", { ambient, reducedMotion });
  const beacon = ambientMode("beacon", { ambient, reducedMotion });
  const transient = ambientMode("transient", { ambient, reducedMotion });
  return useMemo(() => ({ drift, beacon, transient }), [drift, beacon, transient]);
}

/** Runs a view's loops under the ambient policy until the view or the modes change. */
function runLoops(view: PlaceView, modes: LoopModes): () => void {
  const animations = placeLoops(view, modes);
  if (animations.length === 0) return () => undefined;
  const unregister = registerAmbientLoop({
    setPaused(paused) {
      for (const animation of animations) {
        if (paused) animation.pause();
        else animation.play();
      }
    },
  });
  return () => {
    unregister();
    for (const animation of animations) animation.cancel();
  };
}

/** The world picture of `place` for the settled window, in zoomed CSS px as a portal's viewport is. */
export function worldRequest(place: PlaceRef, dpr: number): PlaceRequest {
  const size = windowSizeStore.getSnapshot();
  const zoom = rootZoom();
  return {
    place,
    kind: "world",
    w: size.width / zoom,
    h: size.height / zoom,
    dpr: worldDpr(dpr),
    framing: framingOf(place, "world"),
    lite: false,
  };
}

/** The panels the glass shows through: the rail and the peers column (soft), the stage (deep). */
const GLASS_PANELS = {
  soft: [
    '[data-scope="shell"][data-part="nav"]',
    '[data-scope="shell"][data-part="context"] > [data-scope="sheet"][data-part="content"]',
  ],
  deep: ['[data-scope="shell"][data-part="stage"]'],
} as const;

/** A rounded rectangle as path commands. */
function roundedPath(x: number, y: number, w: number, h: number, radius: number): string {
  const r = Math.max(0, Math.min(radius, w / 2, h / 2));
  const f = (value: number) => Math.round(value * 100) / 100;
  return (
    `M${f(x + r)} ${f(y)}H${f(x + w - r)}A${f(r)} ${f(r)} 0 0 1 ${f(x + w)} ${f(y + r)}` +
    `V${f(y + h - r)}A${f(r)} ${f(r)} 0 0 1 ${f(x + w - r)} ${f(y + h)}H${f(x + r)}` +
    `A${f(r)} ${f(r)} 0 0 1 ${f(x)} ${f(y + h - r)}V${f(y + r)}A${f(r)} ${f(r)} 0 0 1 ${f(x + r)} ${f(y)}Z`
  );
}

/**
 * Clips the glass to the panels: measured when a panel's or the world's size
 * changes and when the route changes or a portal settles, written once as two
 * variables on the world root (the skin's glass wrappers read them).
 */
function useGlassClip(root: RefObject<HTMLDivElement | null>, route: string, idle: boolean): void {
  useEffect(() => {
    const element = root.current;
    const shell = element?.closest('[data-scope="shell"][data-part="layout"]') ?? null;
    if (element === null || shell === null || !idle) return undefined;
    const panels = { soft: [] as HTMLElement[], deep: [] as HTMLElement[] };
    const targets = () => {
      for (const depth of ["soft", "deep"] as const) {
        panels[depth] = GLASS_PANELS[depth].flatMap((selector) => [...shell.querySelectorAll<HTMLElement>(selector)]);
      }
      return [...panels.soft, ...panels.deep];
    };
    // An unchanged clip is not written again (a write re-rasters the full-window glass layer).
    const measure = () => {
      if (!panels.deep.some(hasSurfaceBox)) return;
      const box = element.getBoundingClientRect();
      if (!box.width || !box.height) return;
      const scale = element.offsetWidth / box.width;
      for (const depth of ["soft", "deep"] as const) {
        const path = panels[depth]
          .filter(hasSurfaceBox)
          .map((panel) => {
            const rect = panel.getBoundingClientRect();
            const radius = Number.parseFloat(getComputedStyle(panel).borderTopLeftRadius) || 0;
            return roundedPath(
              (rect.left - box.left) * scale,
              (rect.top - box.top) * scale,
              rect.width * scale,
              rect.height * scale,
              radius,
            );
          })
          .join("");
        const clip = path === "" ? "inset(100%)" : `path("${path}")`;
        const property = `--night-glass-clip-${depth}`;
        if (element.style.getPropertyValue(property) !== clip) element.style.setProperty(property, clip);
      }
    };
    const watcher = watchSurfaceLayout(element, targets, measure, () => {
      for (const slot of element.querySelectorAll<HTMLElement>("[data-world-slot]")) placeViewIn(slot)?.restoreGlass();
    });
    const changed = new MutationObserver(watcher.refresh);
    changed.observe(shell, { childList: true });
    if (shell.parentElement) changed.observe(shell.parentElement, {
      attributes: true, attributeFilter: ["data-context", "data-drawer", "data-nav-collapsed"],
    });
    return () => { changed.disconnect(); watcher.dispose(); };
  }, [root, route, idle]);
}

export function WorldBackdrop({ place, route, handleRef }: WorldBackdropProps) {
  const root = useRef<HTMLDivElement>(null);
  const slotA = useRef<HTMLDivElement>(null);
  const slotB = useRef<HTMLDivElement>(null);
  const handle = useRef<WorldHandle | null>(null);
  /** The view the last swap sent to the back slot: the only back-slot view this component clears. */
  const retired = useRef<PlaceView | null>(null);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const running = useStore(portalStore, (state) => state.phase !== "idle");
  const size = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, windowSizeStore.getSnapshot);
  const modes = useLoopModes();
  /** Bumped at every swap, so the front view is adopted even between chained portals (PN-C-20). */
  const [swaps, setSwaps] = useState(0);
  const [front, setFront] = useState<PlaceView | null>(null);

  useLayoutEffect(() => {
    if (slotA.current === null || slotB.current === null) return undefined;
    const slots = createWorldHandle([slotA.current, slotB.current], {
      clearSpare: (slot) => {
        const view = placeViewIn(slot);
        if (view !== null) clearPlace(slot, view);
        if (retired.current === view) retired.current = null;
      },
      bitmap: () => {
        const view = placeViewIn(slots.slotA());
        return view === null ? null : textures.get(view.key);
      },
    });
    const world: WorldHandle = {
      ...slots,
      swap() {
        retired.current = placeViewIn(slots.slotA());
        slots.swap();
        setSwaps((count) => count + 1);
      },
    };
    handle.current = world;
    handleRef(world);
    return () => {
      clearPlace(slots.slotA());
      clearPlace(slots.slotB());
      handle.current = null;
      handleRef(null);
    };
  }, [handleRef]);

  // Bring the slots to the place: adopt, build in place, hand to a running portal, or crossfade.
  useEffect(() => {
    const world = handle.current;
    if (world === null || size.width === 0) return undefined;
    const request = worldRequest(place, dpr);
    const key = placeTextureKey(request);
    const back = world.slotB();
    const waiting = placeViewIn(back);
    if (!running && waiting !== null && waiting === retired.current) {
      clearPlace(back);
      retired.current = null;
    }
    const shown = placeViewIn(world.slotA());
    const outgoing = world.slotA();
    if (shown !== null && shown.key === key) {
      setFront(shown);
      return undefined;
    }
    if (shown === null) {
      setFront(buildPlace(world.slotA(), request, { soon: true }));
      return undefined;
    }
    const held = placeViewIn(back);
    if (running) {
      // The ring flight builds its destination itself; any other director gets it here.
      if (held === null || held.key !== key) buildPlace(back, request, { soon: true });
      return undefined;
    }
    const incoming = held !== null && held.key === key ? held : buildPlace(back, request, { soon: true });
    const generation = placeViewGeneration(incoming);
    let fade: Animation | null = null;
    let cancelled = false;
    void incoming.ready.then((painted) => {
      if (cancelled || !painted || world.slotA() !== outgoing || world.slotB() !== back ||
        placeViewGeneration(incoming) !== generation || placeViewIn(back) !== incoming) return;
      const animation = worldFadeAnimation(back);
      fade = animation;
      void animation.finished.then(
        () => {
          if (cancelled || world.slotA() !== outgoing || world.slotB() !== back ||
            placeViewGeneration(incoming) !== generation || placeViewIn(back) !== incoming) return;
          world.swap();
          animation.cancel();
          world.clearSpare?.(outgoing);
        },
        () => undefined,
      );
    });
    return () => {
      cancelled = true;
      fade?.cancel();
      retireCanceledSpare(world, back, () => placeViewIn(back) === incoming && placeViewGeneration(incoming) === generation);
    };
  }, [dpr, place, running, size, swaps]);

  // The portal's textures bake at idle once the world shows, so a first travel never waits for them.
  useEffect(() => {
    if (front === null) return undefined;
    let current = true;
    void front.ready.then((painted) => {
      if (current && painted) bakePortalAtIdle();
    });
    return () => {
      current = false;
    };
  }, [front]);

  // The ambient policy pauses these in place through a portal (the city holds its drifted pose).
  useEffect(() => {
    if (front === null) return undefined;
    return runLoops(front, modes);
  }, [front, modes]);

  useGlassClip(root, route, !running);

  return (
    <div ref={root} data-scope="world" data-part="root" data-route={route} data-decor="" aria-hidden="true"
      className="hub-has-scope hub-scope-world hub-has-part hub-part-root"
    >
      <div ref={slotA} data-scope="world" data-part="slot"
        className="hub-has-scope hub-scope-world hub-has-part hub-part-slot"
      />
      <div ref={slotB} data-scope="world" data-part="slot"
        className="hub-has-scope hub-scope-world hub-has-part hub-part-slot"
      />
      <div data-scope="world" data-part="vignette"
        className="hub-has-scope hub-scope-world hub-has-part hub-part-vignette"
      />
    </div>
  );
}

/** A box resize is taken once it has settled this long (the window's settle, 5.3.4). */
const BOX_SETTLE_MS = 150;

/** A box's size, remembered per look/layout, window and shell panels so a later mount does not read layout again. */
const BOX_SIZE_CACHE = new Map<string, { width: number; height: number }>();
function rememberBoxSize(key: string, size: { width: number; height: number }): void {
  BOX_SIZE_CACHE.delete(key);
  BOX_SIZE_CACHE.set(key, size);
  if (BOX_SIZE_CACHE.size > 32) {
    const oldest = BOX_SIZE_CACHE.keys().next().value;
    if (oldest !== undefined) BOX_SIZE_CACHE.delete(oldest);
  }
}

/**
 * The shell panels that decide how much room a Night place gets: the nav's mode and drawer, the
 * context column's state, and the column's own resized width. Read from the shell's attributes
 * (and the sheet's session width), never from layout, so building this key forces no reflow.
 */
function panelWidthsKey(): string {
  if (typeof document === "undefined") return "none";
  const shell = document.querySelector<HTMLElement>('[data-scope="shell"][data-part="root"]');
  if (shell === null) return "none";
  return `${shell.dataset.sysnav ?? ""}:${shell.dataset.context ?? ""}:${shell.dataset.drawer ?? ""}:${sessionSheetWidth("hub-shell-context") ?? "auto"}`;
}

/**
 * The panel state `panelWidthsKey` names, as state. The shell root's attributes change with the
 * nav, drawer and context modes; the nav, stage and context sheet change size with the layout or
 * the reader's sheet resize. Observing both makes the key follow a panel change instead of
 * waiting for an unrelated NightPlace render. Only the first mount reads the DOM directly.
 */
function usePanelWidthsKey(root: RefObject<HTMLDivElement | null>): string {
  const [key, setKey] = useState(() => panelWidthsKey());
  useEffect(() => {
    const shell = root.current?.closest<HTMLElement>('[data-scope="shell"][data-part="root"]') ?? null;
    if (shell === null) return undefined;
    const read = () => setKey((current) => {
      const next = panelWidthsKey();
      return next === current ? current : next;
    });
    const attributes = new MutationObserver(read);
    attributes.observe(shell, { attributes: true, attributeFilter: ["data-sysnav", "data-context", "data-drawer"] });
    let timer = 0;
    const settled = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(read, BOX_SETTLE_MS);
    };
    const resize = new ResizeObserver(settled);
    for (const selector of [
      '[data-scope="shell"][data-part="nav"]',
      '[data-scope="shell"][data-part="stage"]',
      '[data-scope="shell"][data-part="context"] [data-scope="sheet"][data-part="content"]',
    ]) {
      for (const panel of shell.querySelectorAll<HTMLElement>(selector)) resize.observe(panel);
    }
    return () => {
      attributes.disconnect();
      resize.disconnect();
      window.clearTimeout(timer);
    };
  }, [root]);
  return key;
}

/** A box's CSS size: the first measure at once, later ones once they settle; null before the first. */
function useSettledBoxSize(ref: RefObject<HTMLElement | null>, cacheKey: string): { width: number; height: number } | null {
  const [size, setSize] = useState<{ width: number; height: number } | null>(() => BOX_SIZE_CACHE.get(cacheKey) ?? null);
  useLayoutEffect(() => {
    const element = ref.current;
    if (element === null) return undefined;
    let timer = 0;
    const take = () => {
      const width = element.clientWidth;
      const height = element.clientHeight;
      if (!width || !height) return;
      const next = { width, height };
      rememberBoxSize(cacheKey, next);
      setSize((current) =>
        current !== null && current.width === width && current.height === height ? current : next,
      );
    };
    // A cached box (the same look, use, window and panels seen before) skips the synchronous
    // clientWidth/clientHeight read that would force layout inside an experience switch's
    // capture; the observer confirms it after settling. A key change takes its own cached box
    // before the observer runs, so a widened panel never keeps the old size.
    const cached = BOX_SIZE_CACHE.get(cacheKey);
    if (cached === undefined) take();
    else setSize((current) =>
      current !== null && current.width === cached.width && current.height === cached.height ? current : cached);
    const observer = new ResizeObserver(() => {
      window.clearTimeout(timer);
      timer = window.setTimeout(take, BOX_SETTLE_MS);
    });
    observer.observe(element);
    return () => {
      window.clearTimeout(timer);
      observer.disconnect();
    };
  }, [cacheKey, ref]);
  return size;
}

/**
 * The place in a box of its own, framed on the mockup's focus for `use` and
 * cropped to the box. `live` runs the place's beacons, `trails` its light
 * trails too (the onboarding stage); a box never drifts. While a portal
 * flies a box's loops rest (a box mounted under the flight starts them at
 * Settle, when its panel shows).
 */
export function NightPlace({
  place,
  use,
  lite = false,
  live = false,
  trails = false,
}: {
  place: PlaceRef;
  use: FramingUse;
  lite?: boolean;
  live?: boolean;
  trails?: boolean;
}) {
  const box = useRef<HTMLDivElement>(null);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const layout = useStore(appliedAppearanceStore, (state) =>
    `${state.effective.look}:${state.effective.material}:${state.effective.density}:${state.effective.dpr}`);
  const viewport = typeof window === "undefined" ? "0x0" : `${window.innerWidth}x${window.innerHeight}`;
  const panelKey = usePanelWidthsKey(box);
  const size = useSettledBoxSize(box, `${layout}:${use}:${viewport}:${panelKey}`);
  const modes = useLoopModes();
  const flying = useStore(portalStore, (state) => state.phase !== "idle" && state.phase !== "preparing");
  const [view, setView] = useState<PlaceView | null>(null);
  useLayoutEffect(() => {
    const element = box.current;
    if (element === null || size === null || size.width === 0 || size.height === 0) return;
    const request: PlaceRequest = {
      place,
      kind: "box",
      w: size.width,
      h: size.height,
      dpr,
      framing: framingOf(place, use),
      lite,
    };
    const shown = placeViewIn(element);
    const next = shown !== null && shown.key === placeTextureKey(request) ? shown : buildPlace(element, request);
    setView((current) => (current === next ? current : next));
  }, [dpr, lite, place, size, use]);
  useEffect(() => {
    if (view === null || !live || flying) return undefined;
    return runLoops(view, { drift: "static", beacon: modes.beacon, transient: trails ? modes.transient : "hidden" });
  }, [flying, live, modes, trails, view]);
  return <div ref={box} data-scope="night-place" data-part="box" data-use={use} aria-hidden="true"
    className="hub-has-scope hub-scope-night-place hub-has-part hub-part-box"
  />;
}
