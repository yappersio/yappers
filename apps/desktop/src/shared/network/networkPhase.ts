// What a screen that waits for the P2P network makes of its state (batch 3,
// C27): while the network is still starting, a code that needs it shows the
// look's `NetworkLoader`, never an error; the error, with its retry, stays for
// a real failure (a failed or unconfigured network, or a refusal once it runs).

import type { AppSnapshot } from "../../bridge/backend";

export type NetworkState = AppSnapshot["backend"]["network"]["state"];

/** `connecting` until the network runs, `ready` while it runs, `down` on a failure or with none. */
export type NetworkPhase = "connecting" | "ready" | "down";

/**
 * The phase of `state`; `null` (no snapshot read yet) is still connecting. The backend reports
 * `stopped` from launch until its first start sets `starting`, and after a shutdown that a start
 * follows, so `stopped` is connecting too. `unconfigured` has no network to wait for.
 */
export function networkPhase(state: NetworkState | null): NetworkPhase {
  switch (state) {
    case "ready":
      return "ready";
    case "error":
    case "unconfigured":
      return "down";
    default:
      return "connecting";
  }
}

/** The refusals that only mean "the network is not running yet". */
const NETWORK_WAIT_ERRORS: ReadonlySet<string> = new Set([
  "friend_network_unavailable",
  "scoped_network_unavailable",
]);

export function waitsForNetwork(errorCode: string): boolean {
  return NETWORK_WAIT_ERRORS.has(errorCode);
}

/** A code task as the loader reads it: still working, or failed with a code. */
export type NetworkTask = { phase: "loading" } | { phase: "failed"; errorCode: string };

/**
 * Whether `task` shows the loader (pure): always while it works, and after a
 * refusal that only says the network is not running while it still starts.
 */
export function showsNetworkLoader(network: NetworkPhase, task: NetworkTask): boolean {
  return task.phase === "loading" || (network === "connecting" && waitsForNetwork(task.errorCode));
}
