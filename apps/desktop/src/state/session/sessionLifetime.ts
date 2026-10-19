import { sessionIdentityKey, type SessionIdentity } from "../../shared/session/identity";

export interface CurrentSession extends SessionIdentity { epoch: number; locked?: boolean; current(): boolean }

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
