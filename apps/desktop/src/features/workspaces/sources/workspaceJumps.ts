import { useSyncExternalStore } from "react";

let owner: string | null = null;
const targets = new Map<string, string>();
const listeners = new Set<() => void>();
const keyOf = (spaceId: string, channelId: string) => `${spaceId}:${channelId}`;
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
export function publishWorkspaceJump(accountId: string, spaceId: string, channelId: string, messageId: string | null): void {
  if (owner !== accountId) { targets.clear(); owner = accountId; }
  const key = keyOf(spaceId, channelId);
  if (messageId === null) targets.delete(key); else targets.set(key, messageId);
  for (const listener of listeners) listener();
}
export function useWorkspaceHighlight(accountId: string, spaceId: string, channelId: string): string | null {
  return useSyncExternalStore(subscribe, () => owner === accountId ? targets.get(keyOf(spaceId, channelId)) ?? null : null, () => null);
}
