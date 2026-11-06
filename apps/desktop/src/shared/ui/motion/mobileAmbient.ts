// The phone's ambient budget (mobile overhaul, F8): a mobile kit's ambient loops go through the
// shared policy (appearance setting, reduced motion, hidden window, idle, portals), and at most
// MOBILE_AMBIENT_LIMIT of them run at once; a loop past the limit shows its static frame. The
// shell also pauses every loop while the software keyboard is open (and the policy, as on the
// desktop, while a list scrolls).

import { useEffect, type RefObject } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../theme/applyAppearance";
import { ambientMode, holdAmbient, registerAmbientLoop, type AmbientLayer } from "./ambientPolicy";

/** The most ambient loops a phone screen runs at once. */
export const MOBILE_AMBIENT_LIMIT = 2;

let running = 0;

/** Claims one of the phone's ambient slots; null when they are all taken. */
export function claimMobileAmbient(): (() => void) | null {
  if (running >= MOBILE_AMBIENT_LIMIT) return null;
  running += 1;
  let released = false;
  return () => {
    if (released) return;
    released = true;
    running -= 1;
  };
}

/** How many of the phone's ambient slots are taken (probes and tests). */
export function mobileAmbientRunning(): number {
  return running;
}

/** `useAmbientLoop` within the phone's budget: builds the loop only when a slot is free. */
export function useMobileAmbientLoop(
  layer: AmbientLayer,
  ref: RefObject<Element | null>,
  animate: (element: Element) => Animation[],
): void {
  const ambient = useStore(appliedAppearanceStore, (state) => state.effective.ambient);
  const reducedMotion = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const mode = ambientMode(layer, { ambient, reducedMotion });
  useEffect(() => {
    const element = ref.current;
    if (element === null || mode !== "run") return undefined;
    const release = claimMobileAmbient();
    if (release === null) return undefined;
    const animations = animate(element);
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
      release();
    };
    // `animate` is a pure description of the loop; a new mode or element rebuilds it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mode, ref]);
}

/** Pauses ambient loops while the software keyboard is open (the policy itself pauses them during scrolls). */
export function installMobileAmbientHolds(root: HTMLElement): () => void {
  let keyboard: (() => void) | null = null;
  const syncKeyboard = () => {
    const open = root.dataset.mobileKeyboard === "open";
    if (open && keyboard === null) keyboard = holdAmbient();
    if (!open && keyboard !== null) { keyboard(); keyboard = null; }
  };
  const observer = new MutationObserver(syncKeyboard);
  observer.observe(root, { attributes: true, attributeFilter: ["data-mobile-keyboard"] });
  syncKeyboard();
  return () => {
    observer.disconnect();
    keyboard?.();
  };
}
