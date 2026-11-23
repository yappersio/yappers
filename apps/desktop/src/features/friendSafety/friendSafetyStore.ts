import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import {
  getFriendSafetyWords,
  setFriendSafetyVerified,
  type FriendSafetyWords,
} from "../../bridge/friendSafetyBridge";

/** One local mark per (this account, friend), so switching accounts never shows another's mark. */
export function friendSafetyKey(accountId: string, peerAccountId: string): string {
  return `${accountId}:${peerAccountId}`;
}

interface FriendSafetyState {
  marks: Record<string, FriendSafetyWords>;
  failed: Record<string, boolean>;
}

export const friendSafetyStore = createStore<FriendSafetyState>(() => ({
  marks: {},
  failed: {},
}));

const pending = new Map<string, Promise<void>>();

function storeMark(key: string, mark: FriendSafetyWords): void {
  friendSafetyStore.setState((state) => ({
    marks: { ...state.marks, [key]: mark },
    failed: { ...state.failed, [key]: false },
  }));
}

/** Reads a friend's words once; the profile entry, chip and dialog share the one read. */
export function loadFriendSafety(accountId: string, peerAccountId: string): Promise<void> {
  const key = friendSafetyKey(accountId, peerAccountId);
  if (friendSafetyStore.getState().marks[key] !== undefined) return Promise.resolve();
  const already = pending.get(key);
  if (already !== undefined) return already;
  const task = getFriendSafetyWords(peerAccountId)
    .then((mark) => storeMark(key, mark))
    .catch(() => {
      friendSafetyStore.setState((state) => ({
        failed: { ...state.failed, [key]: true },
      }));
    })
    .finally(() => {
      pending.delete(key);
    });
  pending.set(key, task);
  return task;
}

/** The person's answer: mark the friend verified, or remove the mark. */
export async function markFriendSafetyVerified(
  accountId: string,
  peerAccountId: string,
  verified: boolean,
): Promise<void> {
  const mark = await setFriendSafetyVerified(peerAccountId, verified);
  storeMark(friendSafetyKey(accountId, peerAccountId), mark);
}

/** A friend's words and this device's mark; `mark` is undefined until the local read finishes. */
export function useFriendSafety(
  accountId: string,
  peerAccountId: string,
): { mark: FriendSafetyWords | undefined; failed: boolean } {
  const key = friendSafetyKey(accountId, peerAccountId);
  const mark = useStore(friendSafetyStore, (state) => state.marks[key]);
  const failed = useStore(friendSafetyStore, (state) => state.failed[key] === true);
  useEffect(() => {
    void loadFriendSafety(accountId, peerAccountId);
  }, [accountId, peerAccountId]);
  return { mark, failed };
}
