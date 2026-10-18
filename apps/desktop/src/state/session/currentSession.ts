import { useSyncExternalStore } from "react";
import { canonicalStore } from "../canonical/canonicalStore";
import { appLockCovers, appLockStore } from "../../features/lock/appLockStore";

import { createCurrentSessions } from "./sessionLifetime";

export { sessionIdentityKey, type SessionIdentity } from "../../shared/session/identity";
export { createCurrentSessions, type CurrentSession } from "./sessionLifetime";

export const currentSessions = createCurrentSessions({
  identity() {
    const load = canonicalStore.getState().loadState;
    if (appLockCovers(appLockStore.getState()) || load.kind !== "ready" ||
      load.snapshot.account.state !== "ready" || load.snapshot.account.backupPending) return null;
    const account = load.snapshot.account;
    return { accountId: account.accountId, localDeviceId: account.deviceId, localDeviceGeneration: account.deviceGeneration };
  },
  subscribe(listener) {
    const account = canonicalStore.subscribe(listener), lock = appLockStore.subscribe(listener);
    return () => { account(); lock(); };
  },
});
export function useCurrentSession() {
  return useSyncExternalStore(currentSessions.subscribe, currentSessions.getSnapshot, currentSessions.getSnapshot);
}

/** Calls keep their anonymous lock-screen controls. The lock still changes the
 * lifetime, invalidating commands and notices started before the lock boundary. */
export const currentDeviceSessions = createCurrentSessions({
  identity() {
    const load = canonicalStore.getState().loadState, lock = appLockStore.getState();
    if (lock.status === null || lock.status.keysSealed || load.kind !== "ready" ||
      load.snapshot.account.state !== "ready" || load.snapshot.account.backupPending) return null;
    const account = load.snapshot.account;
    return { accountId: account.accountId, localDeviceId: account.deviceId,
      localDeviceGeneration: account.deviceGeneration, locked: appLockCovers(lock) };
  },
  subscribe(listener) {
    const account = canonicalStore.subscribe(listener), lock = appLockStore.subscribe(listener);
    return () => { account(); lock(); };
  },
});
