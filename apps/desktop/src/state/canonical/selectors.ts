import type { CanonicalState } from "./canonicalStore";

/** This device's network is down or stopped (not merely starting): what it saves reaches others later. */
export const selectNetworkOffline = (state: CanonicalState) =>
  state.loadState.kind === "ready" &&
  (state.loadState.snapshot.backend.network.state === "error" ||
    state.loadState.snapshot.backend.network.state === "stopped");
