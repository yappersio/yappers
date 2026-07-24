import type { CanonicalState } from "./canonicalStore";

export const selectLoadState = (state: CanonicalState) => state.loadState;
export const selectRefreshState = (state: CanonicalState) => state.refreshState;
export const selectAcceptedRevision = (state: CanonicalState) => state.revision;
