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

type Dirty = { accountId: string | null; full: boolean; spaces: Set<string> };
const dirty = new WeakMap<ScopedSpaceQueryStore, Dirty>();
function markDirty(store: ScopedSpaceQueryStore, spaceIds?: readonly string[]): void {
  const accountId = store.getState().accountId;
  let pending = dirty.get(store);
  if (pending?.accountId !== accountId) pending = undefined;
  pending ??= { accountId, full: false, spaces: new Set() };
  if (spaceIds === undefined) pending.full = true;
  else for (const id of spaceIds) pending.spaces.add(id);
  if (pending.spaces.size > 200) pending.full = true;
  dirty.set(store, pending);
}
/** Initial/manual reads refresh the complete summary. Events queue named Space deltas. */
export function fetchScopedSpacesDashboard(store: ScopedSpaceQueryStore): Promise<void> {
  markDirty(store);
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
export function scheduleScopedSpacesDashboardRefresh(store: ScopedSpaceQueryStore, spaceIds?: readonly string[]): void {
  if (!readers.has(store)) return;
  markDirty(store, spaceIds);
  if (waiting.has(store)) return;
  waiting.set(store, setTimeout(() => {
    waiting.delete(store);
    if (readers.has(store) && dirty.has(store)) void coalesceLoad(store, SCOPED_SPACES_DASHBOARD_KEY, () => fetchOnce(store));
  }, DASHBOARD_REFRESH_DELAY_MS));
}
async function fetchOnce(store: ScopedSpaceQueryStore): Promise<void> {
  const accountId = store.getState().accountId;
  const pending = dirty.get(store);
  if (accountId === null || pending?.accountId !== accountId) return;
  dirty.delete(store);
  const key = SCOPED_SPACES_DASHBOARD_KEY;
  const generation = nextRequestGeneration();
  const previous = store.getState().entries[key];
  const spaces = previous?.kind === "spacesDashboard" ? previous.spaces : [];
  const selection = !pending.full && previous?.kind === "spacesDashboard" && previous.status !== "loading" ? [...pending.spaces] : undefined;
  store.getState().replace(key, { kind: "spacesDashboard", status: spaces.length ? "refreshing" : "loading",
    spaces, requestGeneration: generation, errorCode: null });
  try {
    const fresh = await (selection === undefined ? scopedSpacesDashboard(accountId) : scopedSpacesDashboard(accountId, selection));
    if (store.getState().accountId !== accountId || !isLatestGeneration(store, key, generation)) return;
    const merged = new Map(spaces.map((space) => [space.spaceId, space]));
    if (selection !== undefined) {
      for (const id of selection) if (!fresh.some((space) => space.spaceId === id)) merged.delete(id);
      for (const space of fresh) merged.set(space.spaceId, space);
    }
    store.getState().replace(key, { kind: "spacesDashboard", status: "ready", spaces: selection === undefined ? fresh : [...merged.values()],
      requestGeneration: generation, errorCode: null });
  } catch (error) {
    if (store.getState().accountId !== accountId || !isLatestGeneration(store, key, generation)) return;
    markDirty(store, selection);
    store.getState().replace(key, { kind: "spacesDashboard", status: "error", spaces,
      requestGeneration: generation, errorCode: commandErrorCode(error) });
  }
}
