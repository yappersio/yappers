import {
  canonicalStore,
  useCanonicalStore,
  type CanonicalState,
} from "../../state/canonical/canonicalStore";

import { networkPhase, type NetworkPhase } from "./networkPhase";

function phaseOf(state: CanonicalState): NetworkPhase {
  return networkPhase(
    state.loadState.kind === "ready" ? state.loadState.snapshot.backend.network.state : null,
  );
}

/** The network's phase as the accepted app snapshot reports it. */
export function useNetworkPhase(): NetworkPhase {
  return useCanonicalStore(phaseOf);
}

/** The same phase read once, for an answer that lands outside render. */
export function currentNetworkPhase(): NetworkPhase {
  return phaseOf(canonicalStore.getState());
}
