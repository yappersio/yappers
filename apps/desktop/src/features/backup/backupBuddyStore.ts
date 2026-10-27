import { recentPress } from "../../shared/ui/motion/morphOrigin";
import { createStore } from "zustand/vanilla";
import { loadAccountBackupStatus, type AccountBackupStatus } from "../settings/accountStateExport";
export const backupBuddyStore = createStore<{
  accountId: string | null;
  status: AccountBackupStatus | null;
  flow: { peer: string; name: string; origin: HTMLElement | DOMRect | null } | null;
}>(() => ({ accountId: null, status: null, flow: null }));
let generation = 0;
let revision = 0;
let pending: Promise<void> | null = null;
let again = false;
export function activateBackupBuddies(accountId: string | null) {
  generation++;
  revision++;
  pending = null;
  again = false;
  backupBuddyStore.setState({ accountId, status: null, flow: null });
}
/** An authoritative command answer wins over older in-flight status reads. */
export function applyBackupBuddyStatus(accountId: string, status: AccountBackupStatus | null) {
  if (backupBuddyStore.getState().accountId !== accountId) return;
  revision++;
  backupBuddyStore.setState({ status });
}
export function refreshBackupBuddies(): Promise<void> {
  if (pending) {
    again = true;
    return pending;
  }
  const run = generation,
    owner = backupBuddyStore.getState().accountId;
  if (!owner) return Promise.resolve();
  const stamp = ++revision;
  again = false;
  const task: Promise<void> = loadAccountBackupStatus()
    .then((status) => {
      if (
        run === generation &&
        stamp === revision &&
        owner === backupBuddyStore.getState().accountId
      )
        backupBuddyStore.setState({ status });
    })
    .finally(() => {
      if (pending !== task) return;
      pending = null;
      if (again && run === generation) return refreshBackupBuddies();
    });
  pending = task;
  return task;
}
export function openBackupBuddy(peer: string, name: string, origin: HTMLElement | null = null) {
  const pressed = origin ?? (typeof document !== "undefined" ? recentPress() : null);
  const box = pressed?.getBoundingClientRect() ?? null;
  if (backupBuddyStore.getState().accountId) {
    backupBuddyStore.setState({ flow: { peer, name, origin: box } });
  }
}
