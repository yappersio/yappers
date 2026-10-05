import { anatomyProps } from "../../../ui/anatomy";
// Open Sky's world (design-system 4.1 "Backdrop", 5.3.1; the mockup's
// `.world`): the Space's place alive behind the paper sheets. Bottom to top:
//
//   1. the drift layer (scale 1 to 1.04 over 120 s, ambient `drift`) holding
//      the two world slots a portal swaps, each a place canvas (the baked
//      world, 1.5 % oversized) under its tilt-shift copy (blurred once,
//      masked to the lower half) and the sunlight and atmosphere gradient
//      (in each slot, so a portal can bring them in with its new world);
//      one loop moves both, so the spare slot never animates on its own;
//   2. three soft cloud shadows sliding across (ambient `decor`);
//   3. a small flock of birds by day (ambient `transient`);
//   4. with the glass material, the baked glass (T2): the world's blurred
//      copy under the light, clipped to the title strip's glass pills by a
//      static `clip-path: path()`, recomputed whenever a pill can move or
//      change (the bar's parts resize, a pill comes or goes, the status pill
//      speaks), drifting with the world.
//
// The world is painted imperatively (portal/layers.ts): a world that shows
// nothing yet is painted in place; while a portal runs a new place goes to
// the back slot (the engine swaps the slots at Settle); outside a portal a
// new place fades in over the old one before the slots swap. The portal's
// per-look textures bake in small steps at idle once the world is up, and
// stop when the look changes. Nothing reads layout while anything animates;
// the ambient policy pauses every loop in place, and no loop runs where
// nothing shows (forced colours hide the world).

import { useEffect, useLayoutEffect, useRef, useSyncExternalStore, type RefObject } from "react";
import { useStore } from "zustand";

import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import type { WorldBackdropProps } from "../../../theme/decorSlots";
import type { LookId } from "../../../theme/experiences";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { WorldHandle } from "../../../theme/themePack";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
import { useAmbientLoop, type AmbientLayer } from "../../../ui/motion/ambientPolicy";
import { portalStore } from "../../../ui/portal/portalStore";
import { textures } from "../../../ui/portal/textureCache";
import { windowSizeStore, worldKey } from "../../../ui/portal/worldBakeQueue";
import { createWorldHandle, retireCanceledSpare } from "../../../ui/portal/worldSlots";
import {
  CLOUD_SHADOWS,
  WORLD_PARTS,
  bakeSkyTexturesAtIdle,
  birdAnimations,
  cloudShadowAnimations,
  clearWorldSlot,
  crossfadeWorld,
  driftAnimations,
  paintGlass,
  paintWorldSlot,
  slotPainted,
  slotShows,
  worldSlotGeneration,
} from "../portal/layers";

/** The title strip's glass pills (the mockup's `.glass`), inside the title bar: the baked glass shows through them. */
const GLASS_PILLS = [
  '[data-scope="shell"][data-part="wordmark"]',
  '[data-shell-part="drawer-toggle"]',
  '[data-scope="search-pill"][data-part="root"]',
  '[data-scope="status-pill"][data-part="root"]:not([data-quiet])',
  '[data-scope="sysnav"][data-part="root"]',
  '[data-scope="window-controls"][data-part="root"]',
].join(", ");

/** A rounded rectangle as path commands (the pills are fully rounded). */
function pillPath(x: number, y: number, w: number, h: number): string {
  const r = Math.min(w, h) / 2;
  const f = (value: number) => Math.round(value * 100) / 100;
  return (
    `M${f(x + r)} ${f(y)}H${f(x + w - r)}A${f(r)} ${f(r)} 0 0 1 ${f(x + w)} ${f(y + r)}` +
    `V${f(y + h - r)}A${f(r)} ${f(r)} 0 0 1 ${f(x + w - r)} ${f(y + h)}H${f(x + r)}` +
    `A${f(r)} ${f(r)} 0 0 1 ${f(x)} ${f(y + h - r)}V${f(y + r)}A${f(r)} ${f(r)} 0 0 1 ${f(x + r)} ${f(y)}Z`
  );
}

/**
 * Clips the glass layer to the pills, written once per change (CSSOM). The
 * pills are found again on every measure; a measure runs when the layer or
 * any part of the title bar resizes (a pill moves when the places row or a
 * gap changes width, without resizing itself) and when a pill comes, goes
 * or turns quiet.
 */
function useGlassClip(layer: RefObject<HTMLDivElement | null>) {
  useLayoutEffect(() => {
    const element = layer.current;
    const bar = element
      ?.closest('[data-scope="shell"][data-part="layout"]')
      ?.querySelector<HTMLElement>(':scope > [data-scope="shell"][data-part="titlebar"]');
    if (element === null || element === undefined || bar === null || bar === undefined) return undefined;
    const measure = () => {
      const box = element.getBoundingClientRect();
      const scale = box.width === 0 ? 1 : element.offsetWidth / box.width;
      const path = [...bar.querySelectorAll<HTMLElement>(GLASS_PILLS)]
        .map((pill) => {
          resized.observe(pill);
          const rect = pill.getBoundingClientRect();
          if (rect.width === 0 || rect.height === 0) return "";
          return pillPath((rect.left - box.left) * scale, (rect.top - box.top) * scale, rect.width * scale, rect.height * scale);
        })
        .join("");
      element.style.clipPath = path === "" ? "inset(100%)" : `path("${path}")`;
    };
    const resized = new ResizeObserver(measure);
    resized.observe(element);
    resized.observe(bar);
    for (const child of bar.children) resized.observe(child);
    for (const list of bar.querySelectorAll('[data-scope="switcher"][data-part="list"]')) resized.observe(list);
    // A mutation measures at the next frame, with the frame's own layout, never inside a commit.
    let frame = 0;
    const changed = new MutationObserver(() => {
      if (frame === 0) {
        frame = requestAnimationFrame(() => {
          frame = 0;
          measure();
        });
      }
    });
    changed.observe(bar, { subtree: true, childList: true, attributes: true, attributeFilter: ["data-quiet"] });
    return () => {
      cancelAnimationFrame(frame);
      resized.disconnect();
      changed.disconnect();
    };
  }, [layer]);
}

/** One ambient loop, mounted only where it can be seen (so no loop animates a hidden element). */
export function AmbientLoop({
  layer,
  target,
  build,
}: {
  layer: AmbientLayer;
  target: RefObject<Element | null>;
  build: (element: Element) => Animation[];
}) {
  useAmbientLoop(layer, target, build);
  return null;
}

const driftLayer = (element: Element) => driftAnimations([element]);

/** The cloud shadows' loops across a window `width` wide. */
export function shadowLoops(width: number): (element: Element) => Animation[] {
  return (element) => cloudShadowAnimations([...element.querySelectorAll('[data-scope="world"][data-part="shadow"]')], width);
}

/**
 * The flock's three birds (the mockup's `.world__birds` paths), each in a box
 * around its own wings, so it flaps about its own base (`transform-box:
 * fill-box` in the mockup) on an HTML layer the compositor can run.
 */
const BIRDS = [
  { d: "M4 12 q5 -6 10 0 q5 -6 10 0", x: 4, y: 9, w: 20, h: 3 },
  { d: "M26 4 q4 -5 8 0 q4 -5 8 0", x: 26, y: 1.5, w: 16, h: 2.5 },
  { d: "M40 18 q3.5 -4 7 0 q3.5 -4 7 0", x: 40, y: 16, w: 14, h: 2 },
] as const;

/**
 * A small flock crossing the sky band now and then, by day only (ambient
 * `transient`), across a window `width` wide (keyed by it, so a settled
 * resize builds its crossing again). At rest it waits off the window's start
 * edge, as in the mockup's static frame, so nothing hides it.
 */
export function Flock({ width }: { width: number }) {
  const flock = useRef<HTMLDivElement>(null);
  useAmbientLoop("transient", flock, (element) =>
    birdAnimations(element, [...element.querySelectorAll('[data-scope="world"][data-part="bird"]')], width),
  );
  return (
    <div ref={flock} data-scope="world" data-part="birds" className="hub-has-scope hub-scope-world hub-has-part hub-part-birds">
      {BIRDS.map((bird) => (
        <span
          key={bird.d}
          data-scope="world"
          data-part="bird"
          style={{ left: `${bird.x}px`, top: `${bird.y}px`, width: `${bird.w}px`, height: `${bird.h}px` }} className="hub-has-scope hub-scope-world hub-has-part hub-part-bird"
        >
          <svg width={bird.w} height={bird.h} viewBox={`${bird.x} ${bird.y} ${bird.w} ${bird.h}`} focusable="false">
            <path d={bird.d} />
          </svg>
        </span>
      ))}
    </div>
  );
}

/** The baked glass (T2), mounted with the glass material only. */
function GlassLayer({ place, look, dpr, loops }: { place: PlaceRef; look: LookId; dpr: number; loops: boolean }) {
  const layer = useRef<HTMLDivElement>(null);
  const drift = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const size = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, windowSizeStore.getSnapshot);
  const glassKey = worldKey(place, { look, dpr, width: size.width, height: size.height }, "world-glass");
  const ready = useSyncExternalStore(
    textures.subscribe,
    () => textures.has(glassKey),
    () => false,
  );
  const artwork = false; // Catalog pixels are already look-authored; generated pixels retain their kit grade.
  useEffect(() => {
    if (!ready || canvas.current === null) return;
    paintGlass(canvas.current, glassKey, textures, look, artwork, size);
  }, [artwork, glassKey, look, ready, size]);
  useGlassClip(layer);
  return (
    <div ref={layer} data-scope="world" data-part="glass" className="hub-has-scope hub-scope-world hub-has-part hub-part-glass">
      <div ref={drift} data-scope="world" data-part="world-layer" className="hub-has-scope hub-scope-world hub-has-part hub-part-world-layer">
        <canvas ref={canvas} data-scope="world" data-part="glass-copy" className="hub-has-scope hub-scope-world hub-has-part hub-part-glass-copy" />
      </div>
      <div data-scope="world" data-part="light" className="hub-has-scope hub-scope-world hub-has-part hub-part-light" />
      {loops && <AmbientLoop layer="drift" target={drift} build={driftLayer} />}
    </div>
  );
}

export function WorldBackdrop({ place, route, handleRef }: WorldBackdropProps) {
  const drift = useRef<HTMLDivElement>(null);
  const slotA = useRef<HTMLDivElement>(null);
  const slotB = useRef<HTMLDivElement>(null);
  const shadows = useRef<HTMLDivElement>(null);
  const handle = useRef<WorldHandle | null>(null);

  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const glassMaterial = useStore(appliedAppearanceStore, (state) => state.effective.material === "glass");
  // Forced colours hide the world: nothing of it animates then.
  const loops = !useStore(appliedAppearanceStore, (state) => state.env.forcedColors);
  const artwork = false; // Catalog pixels are already look-authored; generated pixels retain their kit grade.
  const { width } = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, windowSizeStore.getSnapshot);

  // The world texture of this place.
  const world = usePlaceArt({ place, kind: "world", size: 0 });
  const key = world.status === "bitmap" ? world.key : null;

  // The handle outlives place changes: the bitmap on screen is read at call time.
  const shownKey = useRef<string | null>(null);
  shownKey.current = key;
  useLayoutEffect(() => {
    if (slotA.current === null || slotB.current === null) return undefined;
    const created = createWorldHandle([slotA.current, slotB.current], {
      clearSpare: clearWorldSlot,
      bitmap: () => {
        const current = shownKey.current;
        const front = handle.current?.slotA();
        return current !== null && front !== undefined && slotShows(front, current) ? textures.get(current) : null;
      },
    });
    handle.current = created;
    handleRef(created);
    return () => {
      clearWorldSlot(created.slotA());
      clearWorldSlot(created.slotB());
      handle.current = null;
      handleRef(null);
    };
  }, [handleRef]);

  // Paint the place: into the back slot while a portal runs (the engine swaps
  // them at Settle), else fade it in over the old world and swap here.
  useEffect(() => {
    const current = handle.current;
    if (key === null || current === null) return undefined;
    const running = portalStore.getState().phase !== "idle";
    const front = current.slotA();
    if (slotShows(front, key)) return undefined;
    // A world that shows nothing yet (just mounted, even inside a portal) is painted in place.
    if (!slotPainted(front)) {
      paintWorldSlot(front, key, textures, look, artwork, dpr);
      return undefined;
    }
    if (running) {
      paintWorldSlot(current.slotB(), key, textures, look, artwork, dpr);
      return undefined;
    }
    const back = current.slotB();
    if (!paintWorldSlot(back, key, textures, look, artwork, dpr)) return undefined;
    const generation = worldSlotGeneration(back);
    const fade = crossfadeWorld(back);
    let done = false;
    let cancelled = false;
    void fade.finished.then(
      () => {
        if (cancelled || current.slotA() !== front || current.slotB() !== back ||
          worldSlotGeneration(back) !== generation || !slotShows(back, key)) {
          fade.cancel();
          return;
        }
        done = true;
        current.swap();
        fade.cancel();
        current.clearSpare?.(front);
      },
      () => undefined,
    );
    return () => {
      cancelled = true;
      if (!done) {
        fade.cancel();
        retireCanceledSpare(current, back, () => worldSlotGeneration(back) === generation && slotShows(back, key));
      }
    };
  }, [artwork, dpr, key, look]);

  // The portal's per-look textures bake at idle once the world is up, so the first travel
  // never waits for them; a look change or an unmount stops the bakes of the old look.
  useEffect(() => {
    if (look !== "sky-light" && look !== "sky-dark") return undefined;
    return bakeSkyTexturesAtIdle(look, dpr, textures);
  }, [dpr, look]);

  const slot = (ref: RefObject<HTMLDivElement | null>) => (
    <div ref={ref} data-scope="world" data-part="slot" className="hub-has-scope hub-scope-world hub-has-part hub-part-slot">
      <canvas {...anatomyProps("canvas", {
"data-scope": "world",
"data-part": WORLD_PARTS.place
})} />
      <canvas {...anatomyProps("canvas", {
"data-scope": "world",
"data-part": WORLD_PARTS.soft
})} />
      <div data-scope="world" data-part="light" className="hub-has-scope hub-scope-world hub-has-part hub-part-light" />
    </div>
  );

  return (
    <div data-scope="world" data-part="root" data-route={route} data-decor="" aria-hidden="true" className="hub-has-scope hub-scope-world hub-has-part hub-part-root">
      <div ref={drift} data-scope="world" data-part="world-layer" className="hub-has-scope hub-scope-world hub-has-part hub-part-world-layer">
        {slot(slotA)}
        {slot(slotB)}
      </div>
      <div ref={shadows} data-scope="world" data-part="shadows" className="hub-has-scope hub-scope-world hub-has-part hub-part-shadows">
        {CLOUD_SHADOWS.map((shadow) => (
          <i
            key={shadow.y}
            data-scope="world"
            data-part="shadow"
            style={{ top: `${shadow.y}px`, width: `${shadow.w}px`, height: `${shadow.w * 0.42}px` }} className="hub-has-scope hub-scope-world hub-has-part hub-part-shadow"
          />
        ))}
      </div>
      {loops && look === "sky-light" && <Flock key={`flock-${width}`} width={width} />}
      {glassMaterial && <GlassLayer place={place} look={look} dpr={dpr} loops={loops} />}
      {loops && <AmbientLoop layer="drift" target={drift} build={driftLayer} />}
      {loops && <AmbientLoop key={`shadows-${width}`} layer="decor" target={shadows} build={shadowLoops(width)} />}
    </div>
  );
}
