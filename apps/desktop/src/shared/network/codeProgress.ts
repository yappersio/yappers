// What a code that is being made says while it works. The backend reports no phases for a code
// (it only answers once), so the steps are honest and generic: the network's real state, then
// time spent since the code was asked for. Never a percentage.

import type { NetworkPhase } from "./networkPhase";

export type CodeStep = "connecting" | "preparing" | "publishing" | "slow";

/** After the network runs, "preparing" lasts this long before the code is being published. */
export const CODE_PUBLISHING_AFTER_MS = 4_000;
/** Past this long a code is taking longer than usual and offers Try again. */
export const CODE_SLOW_AFTER_MS = 20_000;

export function codeStep(network: NetworkPhase, elapsedMs: number): CodeStep {
  if (elapsedMs >= CODE_SLOW_AFTER_MS) return "slow";
  if (network === "connecting") return "connecting";
  return elapsedMs >= CODE_PUBLISHING_AFTER_MS ? "publishing" : "preparing";
}

/** The next moment (ms since start) at which `codeStep` can change, or null when it is final. */
export function nextCodeStepAt(elapsedMs: number): number | null {
  if (elapsedMs < CODE_PUBLISHING_AFTER_MS) return CODE_PUBLISHING_AFTER_MS;
  if (elapsedMs < CODE_SLOW_AFTER_MS) return CODE_SLOW_AFTER_MS;
  return null;
}
