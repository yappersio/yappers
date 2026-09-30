import type { CanonicalState } from "./canonicalStore";

export const selectLoadState = (state: CanonicalState) => state.loadState;
export const selectRefreshState = (state: CanonicalState) => state.refreshState;
export const selectAcceptedRevision = (state: CanonicalState) => state.revision;

/** This device's network is down or stopped (not merely starting): what it saves reaches others later. */
export const selectNetworkOffline = (state: CanonicalState) =>
  state.loadState.kind === "ready" &&
  (state.loadState.snapshot.backend.network.state === "error" ||
    state.loadState.snapshot.backend.network.state === "stopped");
