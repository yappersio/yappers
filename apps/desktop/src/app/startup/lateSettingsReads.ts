// Device settings read once at the start. A phone can get there before its account is open, which
// refuses the read; the answer then stayed an error until someone pressed Retry. Once the account
// is open, what could not be read is read again, a few times, a little later each time.

import { useEffect } from "react";

import { connectionPrivacyStore, loadConnectionPrivacy } from "../../features/connectionPrivacy/connectionPrivacyStore";
import { refreshDeadhandStatus } from "../../features/deadhand/deadhandRuntime";
import { deadhandStore } from "../../features/deadhand/deadhandStore";

const WAITS_MS = [0, 1_000, 4_000, 15_000];

export interface LateRead {
  failed(): boolean;
  read(): Promise<void>;
}

const READS: readonly LateRead[] = [
  { failed: () => connectionPrivacyStore.getState().error !== null, read: loadConnectionPrivacy },
  { failed: () => deadhandStore.getState().unreadable, read: refreshDeadhandStatus },
];

/** Reads again whatever of `reads` failed; returns the stop. */
export function rereadFailed(reads: readonly LateRead[]): () => void {
  const timers = WAITS_MS.map((wait) => setTimeout(() => {
    for (const read of reads) if (read.failed()) void read.read();
  }, wait));
  return () => timers.forEach(clearTimeout);
}

export function useLateSettingsReads(openAccountId: string | null): void {
  useEffect(() => (openAccountId === null ? undefined : rereadFailed(READS)), [openAccountId]);
}
