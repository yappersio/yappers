import { useSyncExternalStore } from "react";
import { scopedPreviewJoin } from "../../bridge/linkPreviewBridge";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { appLockCovers, appLockStore } from "../lock/appLockStore";
import { createInvitePreviewCache, type InvitePreviewCache } from "./invitePreviewCache";

export interface InvitePreviewSession {
  epoch: number;
  accountId: string;
  cache: InvitePreviewCache;
  current(): boolean;
}

/** A session is a lifetime, not merely an account id. Subscriptions observe ABA even
 * when React batches the intermediate identity/lock changes out of its renders. */
export function createInvitePreviewSessions(deps: {
  identity(): { key: string; accountId: string } | null;
  subscribe(listener: () => void): () => void;
  cache(current: () => boolean): InvitePreviewCache;
}) {
  let key: string | null = null;
  let epoch = 0;
  let session: InvitePreviewSession | null = null;
  const listeners = new Set<() => void>();
  function changed() {
    const identity = deps.identity();
    if ((identity?.key ?? null) === key) return;
    key = identity?.key ?? null;
    const mine = ++epoch;
    const current = () => epoch === mine && deps.identity()?.key === key && key !== null;
    session = identity === null ? null : {
      epoch: mine, accountId: identity.accountId, current, cache: deps.cache(current),
    };
    for (const listener of listeners) listener();
  }
  const unsubscribe = deps.subscribe(changed);
  changed();
  return {
    getSnapshot: () => session,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    dispose() { unsubscribe(); epoch += 1; session = null; listeners.clear(); },
  };
}

export const invitePreviewSessions = createInvitePreviewSessions({
  identity() {
    const load = canonicalStore.getState().loadState;
    if (appLockCovers(appLockStore.getState()) || load.kind !== "ready" ||
      load.snapshot.account.state !== "ready" || load.snapshot.account.backupPending) return null;
    const account = load.snapshot.account;
    return { accountId: account.accountId,
      key: `${account.accountId}:${account.deviceId}:${account.deviceGeneration}` };
  },
  subscribe(listener) {
    const canonical = canonicalStore.subscribe(listener), lock = appLockStore.subscribe(listener);
    return () => { canonical(); lock(); };
  },
  cache: (current) => createInvitePreviewCache({ preview: scopedPreviewJoin, now: Date.now, current }),
});

export function useInvitePreviewSession() {
  return useSyncExternalStore(invitePreviewSessions.subscribe, invitePreviewSessions.getSnapshot,
    invitePreviewSessions.getSnapshot);
}
