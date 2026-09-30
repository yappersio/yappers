// When the app is quiet: no Space portal and no experience switch is running.
// Idle work that paints canvases, decodes images or encodes bitmaps (world
// bakes, texture bakes, artwork variants) waits for it, so it never lands in
// the frames of a portal or a switch. `requestIdleCallback` alone cannot say
// so: WKWebView has no such call, and the polyfill of `main.tsx` is a 1 ms
// timeout with a made-up 50 ms budget, so on the Mac every "idle" task runs
// at once, animation or not (docs/design/perf/p1-memory-and-frames.md, 3.4).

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
 * be quiet, then for idle time, and again when a portal or a switch started
 * meanwhile. Returns the cancel; a cancelled request never runs.
 */
export function requestQuietIdle(callback: IdleRequestCallback): () => void {
  let cancelled = false;
  let handle = 0;
  const request = () => {
    void whenAppQuiet().then(() => {
      if (cancelled) return;
      handle = window.requestIdleCallback((deadline) => {
        if (cancelled) return;
        if (appQuiet()) callback(deadline);
        else request();
      });
    });
  };
  request();
  return () => {
    cancelled = true;
    window.cancelIdleCallback(handle);
  };
}
