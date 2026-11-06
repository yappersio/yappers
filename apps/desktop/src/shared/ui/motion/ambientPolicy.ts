// The ambient policy (design-system 5.4, 2.11). Ambient loops are
// compositor-only animations on pre-built layers (world drift, clouds,
// beacons, empty-state loops). The appearance setting and reduced motion
// choose each loop's mode; pauses (a hidden window, a window unfocused for
// 30 s, 5 minutes without input, a portal or an experience switch, a scroll,
// the context column's dock motion) stop them where they are. A running
// loop, even a composited one, costs a style pass in every frame the main
// thread draws anyway, so the frames of a scroll or a dock motion run
// without them. Modes change rarely and may re-render; pauses are applied
// imperatively to the registered loops, so a portal's Commit never causes a
// React commit. Listeners exist only while a loop is registered, and the
// only timers are the 30 s unfocused and 5 minute idle deadlines and the
// scroll's settle.

import { useEffect, useRef, type RefObject } from "react";
import { useStore } from "zustand";

import type { AppearanceAmbient } from "../../../state/appearance/appearanceSchema";
import { appliedAppearanceStore } from "../../theme/applyAppearance";

/**
 * The ambient layers of design-system 5.4: `drift` (world drift, pans, sweeps),
 * `decor` (clouds, twinkles, lights, bobbing cards), `transient` (birds and
 * light trails, hidden when not running), `beacon` (blinking beacons) and
 * `scene` (empty-state and onboarding stage loops).
 */
export type AmbientLayer = "drift" | "decor" | "transient" | "beacon" | "scene";

/**
 * `run` plays the loop, `slow` plays a beacon's one blink every 10 s,
 * `static` shows the static frame, `hidden` shows nothing.
 */
export type AmbientMode = "run" | "slow" | "static" | "hidden";

export interface AmbientSettings {
  ambient: AppearanceAmbient;
  reducedMotion: boolean;
}

/** The mode of one layer under the appearance settings (the table of design-system 5.4). */
export function ambientMode(layer: AmbientLayer, settings: AmbientSettings): AmbientMode {
  const off = settings.reducedMotion || settings.ambient === "off";
  if (layer === "transient") return !off && settings.ambient === "on" ? "run" : "hidden";
  if (off) return "static";
  if (settings.ambient === "on") return "run";
  return layer === "beacon" ? "slow" : "static";
}

/** Why loops pause where they are; any true field pauses every loop. */
export interface AmbientActivity {
  hidden: boolean;
  /** Unfocused for more than 30 s. */
  unfocused: boolean;
  /** No input for 5 minutes. */
  idle: boolean;
  /** Portals and experience switches in flight. */
  holds: number;
}

export function ambientPaused(activity: AmbientActivity): boolean {
  return activity.hidden || activity.unfocused || activity.idle || activity.holds > 0;
}

/** Unfocused this long pauses ambient loops. */
export const UNFOCUSED_PAUSE_MS = 30_000;
/** Without input this long pauses ambient loops. */
export const IDLE_PAUSE_MS = 5 * 60_000;
/** Loops stay paused this long after the last scroll event. */
export const SCROLL_HOLD_MS = 200;
/** The shell root's mark while the context column docks or undocks (contextDockMotion.ts). */
const DOCK_MOTION = '[data-context-motion="busy"]';

export interface AmbientLoop {
  /** Pauses or resumes the loop's animations where they are (no React work). */
  setPaused(paused: boolean): void;
}

const loops = new Set<AmbientLoop>();
const activity: AmbientActivity = { hidden: false, unfocused: false, idle: false, holds: 0 };
let paused = false;
let detach: (() => void) | null = null;

function apply(): void {
  const next = ambientPaused(activity);
  if (next === paused) return;
  paused = next;
  for (const loop of loops) loop.setPaused(paused);
}

/** Starts the listeners and deadlines while at least one loop is registered. */
function attach(): () => void {
  let unfocusedTimer = 0;
  let idleTimer = 0;
  let lastInput = performance.now();
  const armIdle = (ms: number) => {
    idleTimer = window.setTimeout(() => {
      const quiet = performance.now() - lastInput;
      if (quiet >= IDLE_PAUSE_MS) {
        idleTimer = 0;
        activity.idle = true;
        apply();
      } else {
        armIdle(IDLE_PAUSE_MS - quiet);
      }
    }, ms);
  };
  const onInput = () => {
    lastInput = performance.now();
    if (activity.idle) {
      activity.idle = false;
      apply();
    }
    if (idleTimer === 0) armIdle(IDLE_PAUSE_MS);
  };
  const onVisibility = () => {
    activity.hidden = document.visibilityState === "hidden";
    apply();
  };
  const onBlur = () => {
    window.clearTimeout(unfocusedTimer);
    unfocusedTimer = window.setTimeout(() => {
      activity.unfocused = true;
      apply();
    }, UNFOCUSED_PAUSE_MS);
  };
  const onFocus = () => {
    window.clearTimeout(unfocusedTimer);
    if (activity.unfocused) {
      activity.unfocused = false;
      apply();
    }
  };
  let scrollTimer = 0;
  let scrolling: (() => void) | null = null;
  const onScroll = () => {
    scrolling ??= holdAmbient();
    window.clearTimeout(scrollTimer);
    scrollTimer = window.setTimeout(() => {
      scrolling?.();
      scrolling = null;
    }, SCROLL_HOLD_MS);
  };
  let docking: (() => void) | null = null;
  const onDockMotion = () => {
    const busy = document.querySelector(DOCK_MOTION) !== null;
    if (busy) docking ??= holdAmbient();
    else if (docking !== null) {
      docking();
      docking = null;
    }
  };
  const dock = new MutationObserver(onDockMotion);
  dock.observe(document.documentElement, { subtree: true, attributes: true, attributeFilter: ["data-context-motion"] });
  const inputs = ["pointerdown", "pointermove", "keydown", "wheel"] as const;
  for (const type of inputs) window.addEventListener(type, onInput, { passive: true, capture: true });
  document.addEventListener("visibilitychange", onVisibility);
  document.addEventListener("scroll", onScroll, { passive: true, capture: true });
  window.addEventListener("blur", onBlur);
  window.addEventListener("focus", onFocus);
  onVisibility();
  if (!document.hasFocus()) onBlur();
  onDockMotion();
  armIdle(IDLE_PAUSE_MS);
  return () => {
    for (const type of inputs) window.removeEventListener(type, onInput, { capture: true });
    document.removeEventListener("visibilitychange", onVisibility);
    document.removeEventListener("scroll", onScroll, { capture: true });
    window.removeEventListener("blur", onBlur);
    window.removeEventListener("focus", onFocus);
    dock.disconnect();
    window.clearTimeout(unfocusedTimer);
    window.clearTimeout(idleTimer);
    window.clearTimeout(scrollTimer);
    scrolling?.();
    docking?.();
    activity.hidden = false;
    activity.unfocused = false;
    activity.idle = false;
  };
}

/** Registers a loop; it is told the current pause state at once. */
export function registerAmbientLoop(loop: AmbientLoop): () => void {
  loops.add(loop);
  if (detach === null && typeof window !== "undefined") {
    detach = attach();
    apply();
  }
  loop.setPaused(paused);
  return () => {
    loops.delete(loop);
    if (loops.size > 0 || detach === null) return;
    detach();
    detach = null;
    paused = false;
  };
}

/** Pauses every ambient loop until the returned function runs (portals, experience switches). */
export function holdAmbient(): () => void {
  activity.holds += 1;
  apply();
  let released = false;
  return () => {
    if (released) return;
    released = true;
    activity.holds -= 1;
    apply();
  };
}

/**
 * The mode of an ambient layer, and its registration: `animate` builds the
 * loop's animations on the element when the mode is `run` or `slow` (each
 * layer applies its own slow timing), and the policy pauses them in place.
 */
export function useAmbientLoop(
  layer: AmbientLayer,
  ref: RefObject<Element | null>,
  animate: (element: Element, mode: "run" | "slow") => Animation[],
): AmbientMode {
  const ambient = useStore(appliedAppearanceStore, (state) => state.effective.ambient);
  const reducedMotion = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const mode = ambientMode(layer, { ambient, reducedMotion });
  const build = useRef(animate);
  build.current = animate;
  useEffect(() => {
    const element = ref.current;
    if (element === null || (mode !== "run" && mode !== "slow")) return undefined;
    const animations = build.current(element, mode);
    const unregister = registerAmbientLoop({
      setPaused(next) {
        for (const animation of animations) {
          if (next) animation.pause();
          else animation.play();
        }
      },
    });
    return () => {
      unregister();
      for (const animation of animations) animation.cancel();
    };
  }, [mode, ref]);
  return mode;
}
