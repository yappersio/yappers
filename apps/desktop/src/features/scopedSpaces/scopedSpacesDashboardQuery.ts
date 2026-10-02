import { scopedSpacesDashboard } from "../../bridge/scopedSpacesDashboardBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { coalesceLoad, isLatestGeneration, nextRequestGeneration, SCOPED_SPACES_DASHBOARD_KEY } from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** One current local summary, plus one trailing refresh for a burst of scoped events. */
export function fetchScopedSpacesDashboard(store: ScopedSpaceQueryStore): Promise<void> {
  return coalesceLoad(store, SCOPED_SPACES_DASHBOARD_KEY, () => fetchOnce(store));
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
