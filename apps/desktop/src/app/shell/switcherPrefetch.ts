// Idle prefetch for the switcher (design-system 9.5, owner decision D6): once
// the Space list is known, every member Space's channel list is fetched at
// idle through the existing query function, so switcher items can show real
// unread totals. Every fetch waits for an idle period and at least 100 ms
// after the one before, and none starts while a portal or an experience
// switch animates (a fetch's result commits the switcher): the pass waits for
// both to settle. Lists already cached are skipped. The same pass queues the
// idle world bakes of every Space's place (design-system 5.3.4). A new
// account or a new Space list restarts the pass; a finished or cancelled pass
// leaves no timer or subscription behind.

import { useEffect } from "react";

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { fetchScopedSpaceChannels } from "../../features/scopedSpaces/scopedSpaceQueries";
import { scopedChannelsKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { switchStatusStore } from "../../shared/theme/experienceSwitch";
import { portalStore } from "../../shared/ui/portal/portalStore";
import { queueWorldBakes } from "../../shared/ui/portal/worldBakeQueue";
import { placeOfSpace } from "./spaceTravel";

/** At least this many milliseconds between two channel-list fetches (D6; a logic timer). */
export const PREFETCH_SPACING_MS = 100;
/** The idle callback's deadline before a fetch runs anyway. */
const IDLE_TIMEOUT_MS = 2_000;

/** Whether a portal or an experience switch is animating. */
function animating(): boolean {
  return portalStore.getState().phase !== "idle" || switchStatusStore.getState().phase !== "idle";
}

export function useSwitcherPrefetch(accountId: string, spaces: readonly ScopedSpaceSummary[] | null): void {
  const ids = spaces?.filter((space) => space.isMember).map((space) => space.spaceId) ?? null;
  const key = ids?.join("\n") ?? null;

  useEffect(() => {
    if (key === null) return undefined;
    const queue = key.length === 0 ? [] : key.split("\n");
    let cancelled = false;
    let timer: number | null = null;
    let idle: number | null = null;
    let unsubscribe: (() => void) | null = null;

    queueWorldBakes(queue.map(placeOfSpace).filter((place)=>place.kind==="generated")); // Full catalog files decode on active view/intent, not a Space-list sweep.

    function schedule() {
      timer = null;
      if (cancelled) return;
      if (typeof window.requestIdleCallback === "function") {
        idle = window.requestIdleCallback(step, { timeout: IDLE_TIMEOUT_MS });
      } else {
        timer = window.setTimeout(step, PREFETCH_SPACING_MS);
      }
    }

    // One subscription to both animations; the pass resumes once both are idle.
    function waitForCalm() {
      const check = () => {
        if (animating()) return;
        unsubscribe?.();
        unsubscribe = null;
        schedule();
      };
      const stops = [portalStore.subscribe(check), switchStatusStore.subscribe(check)];
      unsubscribe = () => stops.forEach((stop) => stop());
    }

    function step() {
      idle = null;
      timer = null;
      const store = scopedSpaceQueryStore.getState();
      if (cancelled || store.accountId !== accountId) return;
      if (animating()) {
        waitForCalm();
        return;
      }
      let next = queue.shift();
      while (next !== undefined && store.entries[scopedChannelsKey(next)] !== undefined) next = queue.shift();
      if (next === undefined) return;
      void fetchScopedSpaceChannels(scopedSpaceQueryStore, next);
      if (queue.length > 0) timer = window.setTimeout(schedule, PREFETCH_SPACING_MS);
    }

    schedule();
    return () => {
      cancelled = true;
      if (idle !== null) window.cancelIdleCallback(idle);
      if (timer !== null) window.clearTimeout(timer);
      unsubscribe?.();
    };
  }, [accountId, key]);
}
