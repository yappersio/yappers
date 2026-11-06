// Horizon's world (design-system 4.4 "Backdrop", 5.3.1; the mockup's
// `.world`, `.atmo` and `.horizon`): the place on the globe behind the smoked
// glass. Bottom to top:
//
//   1. the two world slots a portal swaps, each holding, bottom to top, the
//      place (a window and a roll a portal slides and turns, with two empty
//      ghost canvases it fills), the readability atmosphere (static
//      gradients), the globe's limb (a static SVG: the earth shade, the haze,
//      the air, the glow and the sun-coloured horizon line), and a glass pane
//      under each glass surface of the shell (the ornament, the nav, the
//      stage, the context column and the title strip's pills): the place's
//      baked frost (world.ts) cut to the surface, the smoked tint, the
//      specular rim and the panel's shadow. The glass is baked (T2) and lives
//      under the regions, which carry only their content, so a portal can
//      sink and clear each pane on its own while the content fades above it,
//      and the destination slot, above the other, covers both worlds with its
//      own atmosphere, limb and panes;
//   2. the glint, one small sprite turning about the pivot (ambient `decor`),
//      so the light runs along the limb on the compositor.
//
// The world is painted imperatively: a slot that shows nothing yet is painted
// in place; while a portal runs a new place goes to the back slot (the engine
// swaps the slots at Settle); otherwise a new place fades in over the old one,
// whole -- its frost, tint, rim and shadow under every surface -- before the
// slots swap, so the panels look as they do at rest all the way through (a
// page switch never shows them bare, owner 2026-10-24). Panes follow their surfaces through a
// ResizeObserver and the title strip's pills through a mutation observer,
// measured in their callbacks, never in a commit. A measure taken while an
// animation moves a surface (a Space arrival scales and slides the stage)
// reads the moving box, which no resize follows: the panes measure again
// when that animation ends and when a portal settles, so the glass never
// stays where the surface only passed through (owner, 2026-10-03). Nothing
// animates where nothing shows (forced colours hide the world).

import { useEffect, useLayoutEffect, useRef, useSyncExternalStore, type RefObject } from "react";
import { useStore } from "zustand";

import type { WorldBackdropProps } from "../../../theme/decorSlots";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { WorldHandle } from "../../../theme/themePack";
import { portalStore } from "../../../ui/portal/portalStore";
import { textures } from "../../../ui/portal/textureCache";
import { windowSizeStore, type WindowSize } from "../../../ui/portal/worldBakeQueue";
import { createWorldHandle, retireCanceledSpare } from "../../../ui/portal/worldSlots";
import { GLASS_PANES, crossfadeWorld, slotView, type GlassPane } from "../portal/layers";
import {
  bakeHorizonWorld,
  canvasPainted,
  canvasShows,
  clearWorldCanvas,
  frostShown,
  horizonKey,
  paintFrost,
  paintWorld,
  worldCanvasGeneration,
  type FrostBox,
} from "../world";
import { Glint, Limb } from "./Limb";
import { createPaneMeasureSchedule, portalPoseHeld } from "../paneMeasureSchedule";

/** Each glass pane's surfaces, found in the layout. */
const PANE_SURFACES: Readonly<Record<GlassPane, string>> = {
  ornament: '[data-scope="shell"][data-part="titlebar"] [data-scope="sysnav"][data-part="root"]',
  nav: '[data-scope="shell"][data-part="nav"]',
  stage: '[data-scope="shell"][data-part="stage"]',
  context: '[data-scope="shell"][data-part="context"][data-state="docked"] > [data-scope="sheet"][data-part="content"]',
  pills: '[data-scope="status-pill"][data-part="root"]:not([data-quiet])',
};

interface PaneBox extends FrostBox {
  radius: number;
}

interface PaneLayout {
  /** The pane's own box and corner radius, or null while its surface is not on screen. */
  box: PaneBox | null;
  /** The pills pane's clip, in the pane's own coordinates. */
  clip: string | null;
}

/** A rounded rectangle as path commands. */
function roundedPath(x: number, y: number, w: number, h: number, radius: number): string {
  const r = Math.min(radius, w / 2, h / 2);
  const f = (value: number) => Math.round(value * 100) / 100;
  return (
    `M${f(x + r)} ${f(y)}H${f(x + w - r)}A${f(r)} ${f(r)} 0 0 1 ${f(x + w)} ${f(y + r)}` +
    `V${f(y + h - r)}A${f(r)} ${f(r)} 0 0 1 ${f(x + w - r)} ${f(y + h)}H${f(x + r)}` +
    `A${f(r)} ${f(r)} 0 0 1 ${f(x)} ${f(y + h - r)}V${f(y + r)}A${f(r)} ${f(r)} 0 0 1 ${f(x + r)} ${f(y)}Z`
  );
}

/** The panes' boxes in window CSS px (divided by the root zoom), read in an observer callback. */
function measurePanes(root: HTMLElement, layout: Element): Record<GlassPane, PaneLayout> {
  const box = root.getBoundingClientRect();
  const zoom = box.width === 0 ? 1 : root.offsetWidth / box.width;
  const rectOf = (element: Element) => {
    const rect = element.getBoundingClientRect();
    return {
      x: (rect.left - box.left) * zoom,
      y: (rect.top - box.top) * zoom,
      w: rect.width * zoom,
      h: rect.height * zoom,
    };
  };
  const radiusOf = (element: Element) =>
    Number.parseFloat(getComputedStyle(element).borderTopLeftRadius) || 0;
  const panes = {} as Record<GlassPane, PaneLayout>;
  for (const pane of GLASS_PANES) {
    if (pane === "pills") continue;
    const surface = layout.querySelector(PANE_SURFACES[pane]);
    const rect = surface === null ? null : rectOf(surface);
    const shown = surface !== null && rect !== null && rect.w >= 1 && rect.h >= 1;
    panes[pane] = { box: shown ? { ...rect, radius: radiusOf(surface) } : null, clip: null };
  }
  const pills = [...layout.querySelectorAll(PANE_SURFACES.pills)]
    .map((pill) => ({ rect: rectOf(pill), radius: radiusOf(pill) }))
    .filter(({ rect }) => rect.w >= 1 && rect.h >= 1);
  if (pills.length === 0) {
    panes.pills = { box: null, clip: null };
  } else {
    const x = Math.min(...pills.map(({ rect }) => rect.x));
    const y = Math.min(...pills.map(({ rect }) => rect.y));
    const right = Math.max(...pills.map(({ rect }) => rect.x + rect.w));
    const bottom = Math.max(...pills.map(({ rect }) => rect.y + rect.h));
    const clip = pills
      .map(({ rect, radius }) => roundedPath(rect.x - x, rect.y - y, rect.w, rect.h, radius))
      .join("");
    panes.pills = { box: { x, y, w: right - x, h: bottom - y, radius: 0 }, clip: `path("${clip}")` };
  }
  return panes;
}

/**
 * Places one slot's panes under their surfaces and paints each one's frost
 * of the slot's world (none with another material, or while it bakes).
 */
function paintPanes(
  slot: HTMLElement,
  panes: Record<GlassPane, PaneLayout> | null,
  glassKey: string | null,
  target: WindowSize & { dpr: number },
): void {
  const view = slotView(slot);
  for (const name of GLASS_PANES) {
    const { group, own } = view.panes[name];
    const layout = panes?.[name] ?? null;
    if (layout === null || layout.box === null) {
      group.hidden = true;
      frostShown.delete(own);
      continue;
    }
    const { x, y, w, h, radius } = layout.box;
    const shown = `${x},${y},${w},${h},${radius}|${layout.clip ?? ""}|${glassKey ?? ""}|${target.width}x${target.height}@${target.dpr}`;
    // A repaint with the same box, clip, glass and window would draw the same blurred frost.
    if (!group.hidden && !own.hidden && frostShown.get(own) === shown) continue;
    Object.assign(group.style, {
      left: `${Math.round(x * 100) / 100}px`,
      top: `${Math.round(y * 100) / 100}px`,
      width: `${w}px`,
      height: `${h}px`,
      borderRadius: `${radius}px`,
      clipPath: layout.clip ?? "",
    });
    group.hidden = false;
    own.hidden = glassKey === null || !paintFrost(own, glassKey, textures, layout.box, target);
    if (own.hidden) frostShown.delete(own);
    else frostShown.set(own, shown);
  }
}

function Slot({ slot, width }: { slot: RefObject<HTMLDivElement | null>; width: number }) {
  return (
    <div ref={slot} data-scope="world" data-part="slot"
      className="hub-has-scope hub-scope-world hub-has-part hub-part-slot"
    >
      <div data-scope="horizon-world" data-part="window"
        className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-window"
      >
        <div data-scope="horizon-world" data-part="roll"
          className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-roll"
        >
          <canvas data-scope="horizon-world" data-part="place"
            className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-place"
          />
        </div>
        <div data-scope="horizon-world" data-part="roll" data-ghost="1"
          className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-roll"
        >
          <canvas data-scope="horizon-world" data-part="place"
            className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-place"
          />
        </div>
        <div data-scope="horizon-world" data-part="roll" data-ghost="2"
          className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-roll"
        >
          <canvas data-scope="horizon-world" data-part="place"
            className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-place"
          />
        </div>
      </div>
      <div data-scope="horizon-world" data-part="atmo"
        className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-atmo"
      />
      <Limb width={width} />
      {GLASS_PANES.map((pane) => (
        <div key={pane} data-scope="horizon-world" data-part="glass" data-pane={pane} hidden
          className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-glass"
        >
          <canvas data-scope="horizon-world" data-part="frost" data-frost="own" hidden
            className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-frost"
          />
          <canvas data-scope="horizon-world" data-part="frost" data-frost="other" hidden
            className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-frost"
          />
          <div data-scope="horizon-world" data-part="pane" data-pane={pane}
            className="hub-has-scope hub-scope-horizon-world hub-has-part hub-part-pane"
          />
        </div>
      ))}
    </div>
  );
}

/** The paint's completion may update frost/start a fade only while its exact slot lease still holds. */
export function isCurrentLocalWorldPaint(
  world: WorldHandle, front: HTMLElement, slot: HTMLElement, canvas: HTMLCanvasElement, generation: number,
): boolean {
  return worldCanvasGeneration(canvas) === generation && world.slotA() === front &&
    (slot === front || world.slotB() === slot);
}

export function WorldBackdrop({ place, route, handleRef }: WorldBackdropProps) {
  const root = useRef<HTMLDivElement>(null);
  const slotA = useRef<HTMLDivElement>(null);
  const slotB = useRef<HTMLDivElement>(null);
  const handle = useRef<WorldHandle | null>(null);

  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const glass = useStore(appliedAppearanceStore, (state) => state.effective.material === "glass");
  const forced = useStore(appliedAppearanceStore, (state) => state.env.forcedColors);
  const size = useSyncExternalStore(
    windowSizeStore.subscribe,
    windowSizeStore.getSnapshot,
    windowSizeStore.getSnapshot,
  );
  const target = { look, dpr, width: size.width, height: size.height };
  const worldKey = horizonKey("horizon-world", place, target);
  const glassKey = horizonKey("horizon-glass", place, target);
  const ready = useSyncExternalStore(textures.subscribe, () => textures.has(worldKey), () => false);
  const frostReady = useSyncExternalStore(
    textures.subscribe,
    () => textures.has(glassKey),
    () => false,
  );

  // The handle outlives place changes: the bitmap on screen is read at call time.
  const shown = useRef<string | null>(null);
  shown.current = worldKey;
  useLayoutEffect(() => {
    if (slotA.current === null || slotB.current === null) return undefined;
    const created = createWorldHandle([slotA.current, slotB.current], {
      clearSpare: (slot) => {
        frost.current.glassKeys.delete(slot);
        for (const canvas of slot.querySelectorAll<HTMLCanvasElement>("canvas")) clearWorldCanvas(canvas);
      },
      bitmap: () => {
        const key = shown.current;
        const front = handle.current?.slotA();
        if (key === null || front === undefined) return null;
        return canvasShows(slotView(front).place, key) ? textures.get(key) : null;
      },
    });
    handle.current = created;
    handleRef(created);
    return () => {
      for (const slot of [created.slotA(), created.slotB()]) {
        frost.current.glassKeys.delete(slot);
        for (const canvas of slot.querySelectorAll<HTMLCanvasElement>("canvas")) clearWorldCanvas(canvas);
      }
      handle.current = null;
      handleRef(null);
    };
  }, [handleRef]);

  // Bake the place (world and frost) while it is missing; pin both while shown.
  const { width, height } = size;
  useEffect(() => {
    const unpinWorld = textures.pin(worldKey);
    const unpinGlass = textures.pin(glassKey);
    if (!textures.has(worldKey) || !textures.has(glassKey)) {
      void bakeHorizonWorld(place, textures, { look, dpr, width, height }).catch(() => null);
    }
    return () => {
      unpinWorld();
      unpinGlass();
    };
  }, [dpr, glassKey, height, look, place, width, worldKey]);

  // The frost panes' layout, measured in observer callbacks only.
  const panes = useRef<Record<GlassPane, PaneLayout> | null>(null);
  const frost = useRef({ glass, target, glassKeys: new WeakMap<HTMLElement, string>() });
  frost.current.glass = glass;
  frost.current.target = target;
  const repaintFrost = useRef<() => void>(() => undefined);
  repaintFrost.current = () => {
    const current = handle.current;
    if (current === null) return;
    for (const slot of [current.slotA(), current.slotB()]) {
      const key = frost.current.glass ? (frost.current.glassKeys.get(slot) ?? null) : null;
      paintPanes(slot, panes.current, key !== null && textures.has(key) ? key : null, frost.current.target);
    }
  };

  // Paint the place: into the back slot while a portal runs (the engine swaps
  // them at Settle), else fade it in over the old world and swap here.
  useEffect(() => {
    const current = handle.current;
    if (!ready || current === null) return undefined;
    let cancelled = false;
    let fade: Animation | null = null;
    const front = current.slotA();
    const frontPlace = slotView(front).place;
    if (canvasShows(frontPlace, worldKey)) {
      frost.current.glassKeys.set(front, glassKey);
      repaintFrost.current();
      return undefined;
    }
    const running = portalStore.getState().phase !== "idle";
    const slot = !canvasPainted(frontPlace) ? front : current.slotB();
    const canvas = slotView(slot).place;
    const painting = paintWorld(canvas, worldKey, textures);
    const generation = worldCanvasGeneration(canvas);
    void painting.then((painted) => {
      if (cancelled || !painted || !isCurrentLocalWorldPaint(current, front, slot, canvas, generation)) return;
      frost.current.glassKeys.set(slot, glassKey);
      repaintFrost.current();
      if (slot === front || running) return;
      fade = crossfadeWorld(slot);
      void fade.finished.then(
        () => {
          if (cancelled) return;
          if (current.slotA() !== front || current.slotB() !== slot ||
            worldCanvasGeneration(canvas) !== generation || !canvasShows(canvas, worldKey)) {
            fade?.cancel();
            return;
          }
          current.swap();
          fade?.cancel();
          current.clearSpare?.(front);
        },
        () => undefined,
      );
    });
    return () => {
      cancelled = true;
      fade?.cancel();
      retireCanceledSpare(current, slot, () => worldCanvasGeneration(canvas) === generation);
    };
  }, [glassKey, ready, worldKey]);

  // The frost arrives after the world: paint the panes of the slot that shows it.
  useEffect(() => {
    if (frostReady) repaintFrost.current();
  }, [frostReady, glass]);

  // Follow the surfaces: every pane's surface, the layout and the title strip's pills.
  useLayoutEffect(() => {
    const element = root.current;
    const layout = element?.closest('[data-scope="shell"][data-part="layout"]');
    const shell = element?.closest('[data-scope="shell"][data-part="root"]');
    if (element === null || element === undefined || layout === null || layout === undefined) return undefined;
    const awaited = new WeakSet<Animation>();
    let disposed = false;
    const measure = () => {
      panes.current = measurePanes(element, layout);
      repaintFrost.current();
      followMovingSurfaces();
    };
    /** Measures again once each animation now moving a surface, or a box around one, ends. */
    const followMovingSurfaces = () => {
      const surfaces = GLASS_PANES.flatMap((pane) => [
        ...layout.querySelectorAll(PANE_SURFACES[pane]),
      ]);
      for (const animation of document.getAnimations()) {
        const target = animation.effect instanceof KeyframeEffect ? animation.effect.target : null;
        if (target === null || awaited.has(animation) || animation.playState === "finished") continue;
        if (!surfaces.some((surface) => target === surface || target.contains(surface))) continue;
        awaited.add(animation);
        void animation.finished.then(soon, soon);
      }
    };
    // A portal animates these same surfaces and the panes below them. Reading a posed box
    // would bake that displacement into the pane before the portal applies it a second time.
    const schedule = createPaneMeasureSchedule({
      blocked: () => portalPoseHeld(portalStore.getState().phase),
      frame: (callback) => requestAnimationFrame(callback),
      cancelFrame: (id) => cancelAnimationFrame(id),
      measure,
    });
    const soon = () => {
      if (disposed) return;
      observeAll();
      schedule.request();
    };
    // Size deliveries request a measure without re-observing their targets; re-observation
    // would trigger another initial delivery and turn this into a perpetual frame loop.
    const resized = new ResizeObserver(schedule.request);
    const observeAll = () => {
      resized.disconnect();
      resized.observe(element);
      for (const pane of GLASS_PANES) {
        for (const surface of layout.querySelectorAll(PANE_SURFACES[pane])) resized.observe(surface);
      }
    };
    observeAll();
    const titlebar = layout.querySelector('[data-scope="shell"][data-part="titlebar"]');
    const changed = new MutationObserver(soon);
    if (titlebar !== null) {
      changed.observe(titlebar, { subtree: true, childList: true, attributes: true, attributeFilter: ["data-quiet"] });
    }
    if (shell !== null && shell !== undefined) {
      changed.observe(shell, { attributes: true, attributeFilter: ["data-context", "data-drawer", "data-width"] });
    }
    const settled = portalStore.subscribe((state, previous) => {
      if (state.phase !== previous.phase) soon();
    });
    return () => {
      disposed = true;
      schedule.dispose();
      resized.disconnect();
      changed.disconnect();
      settled();
    };
  }, []);

  return (
    <div ref={root} data-scope="world" data-part="root" data-route={route} data-decor="" aria-hidden="true"
      className="hub-has-scope hub-scope-world hub-has-part hub-part-root"
    >
      <Slot slot={slotA} width={size.width} />
      <Slot slot={slotB} width={size.width} />
      {!forced && <Glint key={size.width} width={size.width} layer="decor" />}
    </div>
  );
}
