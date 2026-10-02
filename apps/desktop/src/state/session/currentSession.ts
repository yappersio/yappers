import { useSyncExternalStore } from "react";
import { canonicalStore } from "../canonical/canonicalStore";
import { appLockCovers, appLockStore } from "../../features/lock/appLockStore";

export interface SessionIdentity { accountId: string; localDeviceId: string; localDeviceGeneration: number }
export interface CurrentSession extends SessionIdentity { epoch: number; locked?: boolean; current(): boolean }
export const sessionIdentityKey = (identity: SessionIdentity) =>
  `${identity.accountId}:${identity.localDeviceId}:${identity.localDeviceGeneration}`;

/** Synchronous subscriptions observe A->B->A and lock/unlock even when React coalesces renders. */
export function createCurrentSessions(deps: {
  identity(): (SessionIdentity & { locked?: boolean }) | null;
  subscribe(listener: () => void): () => void;
}) {
  let value: CurrentSession | null = null, key: string | null = null, epoch = 0;
  const listeners = new Set<() => void>();
  function changed() {
    const identity = deps.identity(), next = identity === null ? null : `${sessionIdentityKey(identity)}:${identity.locked === true}`;
    if (next === key) return;
    key = next; const mine = ++epoch;
    value = identity === null ? null : { ...identity, epoch: mine,
      current: () => {
        const current = deps.identity();
        return epoch === mine && current !== null && `${sessionIdentityKey(current)}:${current.locked === true}` === next;
      } };
    for (const listener of listeners) listener();
  }
  const unsubscribe = deps.subscribe(changed); changed();
  return {
    getSnapshot: () => value,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    dispose() { epoch += 1; value = null; unsubscribe(); listeners.clear(); },
  };
}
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
