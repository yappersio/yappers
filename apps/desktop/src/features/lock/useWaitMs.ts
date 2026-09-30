// The time still to wait until `until` (a Unix millisecond, or `null` for no wait), as a countdown
// that re-renders its component whenever the second it shows changes -- at the wait's own second
// boundaries, and exactly when it ends -- and not at all while there is nothing to wait for.

import { useEffect, useState } from "react";

import { backoffRemainingMs } from "./lockModel";

export function useWaitMs(until: number | null): number {
  const [, tick] = useState(0);
  const waitMs = backoffRemainingMs(until, Date.now());
  useEffect(() => {
    if (waitMs <= 0) return undefined;
    const timer = window.setTimeout(() => tick((count) => count + 1), waitMs % 1000 || 1000);
    return () => window.clearTimeout(timer);
  }, [waitMs]);
  return waitMs;
}
