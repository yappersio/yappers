// While the recovery words are on screen, the host keeps the window out of screenshots and screen
// capture where the OS allows it (`secret_capture.rs`), as it does for a shown pairing code: a
// screen share, a screenshot tool or a timeline recorder never gets the words. Every view showing
// them holds the exclusion; the last one to go ends it.

import { invoke } from "@tauri-apps/api/core";
import { useEffect } from "react";

let holders = 0;

function tell(shown: boolean): void {
  // No native side (preview, tests): nothing to cover.
  invoke("recovery_words_capture", { shown }).catch(() => undefined);
}

/** Covers the window for one view showing the words; the returned release ends that hold once. */
export function holdRecoveryWordsCapture(): () => void {
  holders += 1;
  if (holders === 1) tell(true);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    holders -= 1;
    if (holders === 0) tell(false);
  };
}

/** Holds the exclusion while the calling view is mounted. */
export function useRecoveryWordsCapture(): void {
  useEffect(() => holdRecoveryWordsCapture(), []);
}
