// When the app is quiet: no Space portal and no experience switch is running.
// Idle work that paints canvases, decodes images or encodes bitmaps (world
// bakes, texture bakes, artwork variants) waits for it, so it never lands in
// the frames of a portal or a switch. `requestIdleCallback` alone cannot say
// so: an idle frame can still fall inside a portal's animation (WKWebView's
// idle callbacks come from `shared/browser/idleCallback.ts`, the rest of each
// drawn frame).

import { switchStatusStore } from "../../theme/experienceSwitch";
import { portalStore } from "./portalStore";

/** Whether no portal and no experience switch is running now. */
export function appQuiet(): boolean {
  return portalStore.getState().phase === "idle" && switchStatusStore.getState().phase === "idle";
}

/** Resolves once the app is quiet (at once when it is). */
export function whenAppQuiet(): Promise<void> {
  if (appQuiet()) return Promise.resolve();
  return new Promise((resolve) => {
    const check = () => {
      if (!appQuiet()) return;
      stopPortal();
      stopSwitch();
      resolve();
    };
    const stopPortal = portalStore.subscribe(check);
    const stopSwitch = switchStatusStore.subscribe(check);
  });
}

/**
 * Runs `callback` in an idle callback of a quiet app: it waits for the app to
 * be quiet, then for idle time (at most `options.timeout` once quiet), and
 * again when a portal or a switch started meanwhile. Returns the cancel; a
 * cancelled request never runs.
 */
export function requestQuietIdle(callback: IdleRequestCallback, options?: IdleRequestOptions): () => void {
  let cancelled = false;
  let handle = 0;
  const request = () => {
    void whenAppQuiet().then(() => {
      if (cancelled) return;
      handle = window.requestIdleCallback((deadline) => {
        if (cancelled) return;
        if (appQuiet()) callback(deadline);
        else request();
      }, options);
    });
  };
  request();
  return () => {
    cancelled = true;
    window.cancelIdleCallback(handle);
  };
}
