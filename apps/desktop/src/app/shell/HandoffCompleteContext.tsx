// Whether the onboarding handoff cover has finished (design-system 5.3.7).
// The product router mounts under the cover; a screen that must wait for the
// cover to leave (Home's first-Space window) reads this instead of guessing
// from a timer. An account that never ran onboarding starts complete.

import { createContext, useContext } from "react";

export const HandoffCompleteContext = createContext(true);

export function useHandoffComplete(): boolean {
  return useContext(HandoffCompleteContext);
}
