// The destination's arrival signal (design-system 5.3.2 Reveal): a route
// calls this once its scene is committed and laid out; the engine starts
// phase B at max(revealAt, arrival). A layout effect, so the signal comes
// after layout and before paint. `null` or `ready: false` signal nothing.

import { useLayoutEffect } from "react";

import { portalEngine } from "./portalEngine";

export function usePortalArrival(arrivalKey: string | null, ready: boolean): void {
  useLayoutEffect(() => {
    if (arrivalKey !== null && ready) portalEngine.arrive(arrivalKey);
  }, [arrivalKey, ready]);
}
