import type { SessionIdentity } from "../session/identity";
import { accountStorage } from "../storage/scopedStorage";

const key = (session: SessionIdentity, file: string) =>
  `yappers:manual-download:${session.accountId}:${session.localDeviceId}:${session.localDeviceGeneration}:${file}`;

/** Save before removal; if preferences cannot be persisted, do not remove then auto-fetch it again. */
export function rememberLocalRemoval(session: SessionIdentity, file: string): void {
  accountStorage.setItem(key(session, file), "manual");
}

export function permitsAutomaticDownload(session: SessionIdentity | null, file: string): boolean {
  if (session === null) return false;
  try { return accountStorage.getItem(key(session, file)) !== "manual"; }
  catch { return false; } // Manual downloads remain available when browser storage is unavailable.
}
