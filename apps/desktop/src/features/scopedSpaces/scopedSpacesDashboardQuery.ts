import { scopedSpacesDashboard } from "../../bridge/scopedSpacesDashboardBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { coalesceLoad, isLatestGeneration, nextRequestGeneration, SCOPED_SPACES_DASHBOARD_KEY } from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** How long a burst of scoped events gathers before a shown dashboard recomputes once. */
export const DASHBOARD_REFRESH_DELAY_MS = 400;

/** How many mounted dashboards read each store's summary. */
const readers = new WeakMap<ScopedSpaceQueryStore, number>();
/** Each store's waiting burst refresh. */
const waiting = new WeakMap<ScopedSpaceQueryStore, ReturnType<typeof setTimeout>>();

/** One current local summary, plus one trailing refresh for a burst of scoped events. */
export function fetchScopedSpacesDashboard(store: ScopedSpaceQueryStore): Promise<void> {
  return coalesceLoad(store, SCOPED_SPACES_DASHBOARD_KEY, () => fetchOnce(store));
}

/**
 * A mounted dashboard reads the summary (R3-02): it refreshes it now, and scoped events refresh it
 * only while one reads it. The returned release ends the lease and drops a refresh still waiting.
 */
export function leaseScopedSpacesDashboard(store: ScopedSpaceQueryStore): () => void {
  readers.set(store, (readers.get(store) ?? 0) + 1);
  void fetchScopedSpacesDashboard(store);
  let held = true;
  return () => {
    if (!held) return;
    held = false;
    const left = (readers.get(store) ?? 1) - 1;
    if (left > 0) {
      readers.set(store, left);
      return;
    }
    readers.delete(store);
    const timer = waiting.get(store);
    if (timer !== undefined) clearTimeout(timer);
    waiting.delete(store);
  };
}

/**
 * A scoped event that can change the summary: a shown dashboard recomputes once per burst, after
 * the loads the same events asked for (the reader's channel goes first in the backend's queue);
 * with no dashboard shown nothing is recomputed (the summary walks every Space's channels).
 */
export function scheduleScopedSpacesDashboardRefresh(store: ScopedSpaceQueryStore): void {
  if (!readers.has(store) || waiting.has(store)) return;
  waiting.set(store, setTimeout(() => {
    waiting.delete(store);
    if (readers.has(store)) void fetchScopedSpacesDashboard(store);
  }, DASHBOARD_REFRESH_DELAY_MS));
}
async function fetchOnce(store: ScopedSpaceQueryStore): Promise<void> {
  const accountId = store.getState().accountId;
  if (accountId === null) return;
  const key = SCOPED_SPACES_DASHBOARD_KEY;
  const generation = nextRequestGeneration();
  const previous = store.getState().entries[key];
  const spaces = previous?.kind === "spacesDashboard" ? previous.spaces : [];
  store.getState().replace(key, { kind: "spacesDashboard", status: spaces.length ? "refreshing" : "loading",
    spaces, requestGeneration: generation, errorCode: null });
  try {
    const fresh = await scopedSpacesDashboard(accountId);
    if (store.getState().accountId !== accountId || !isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, { kind: "spacesDashboard", status: "ready", spaces: fresh,
      requestGeneration: generation, errorCode: null });
  } catch (error) {
    if (store.getState().accountId !== accountId || !isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, { kind: "spacesDashboard", status: "error", spaces,
      requestGeneration: generation, errorCode: commandErrorCode(error) });
  }
}
