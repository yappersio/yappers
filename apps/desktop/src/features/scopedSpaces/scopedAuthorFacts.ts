// F1: one author's name and look, read by that author's group header alone. A member list change
// publishes the facts it changed; every other header keeps its object and does not re-render.

import { useSyncExternalStore } from "react";

export interface AuthorFacts {
  name: string;
  roleLabel: string | null;
  roleIsUserText: boolean;
  color: string | undefined;
  badge: { icon: string; roleName: string } | null;
  /** A friend's name worn by someone who is not that friend, or null. */
  copiedName: string | null;
  /** Whether another member of this Space shows the same name. */
  sameNameMember: boolean;
}

const facts = new Map<string, AuthorFacts>();
const listeners = new Map<string, Set<() => void>>();

function sameFacts(a: AuthorFacts | undefined, b: AuthorFacts): boolean {
  return a !== undefined && a.name === b.name && a.roleLabel === b.roleLabel &&
    a.roleIsUserText === b.roleIsUserText && a.color === b.color &&
    a.badge?.icon === b.badge?.icon && a.badge?.roleName === b.badge?.roleName &&
    a.copiedName === b.copiedName && a.sameNameMember === b.sameNameMember;
}

/** Publishes every author whose facts changed, and wakes only those headers. */
export function publishAuthorFacts(entries: Iterable<readonly [string, AuthorFacts]>): void {
  const changed: string[] = [];
  for (const [accountId, next] of entries) {
    if (sameFacts(facts.get(accountId), next)) continue;
    facts.set(accountId, next);
    changed.push(accountId);
  }
  for (const accountId of changed) {
    for (const listener of listeners.get(accountId) ?? []) listener();
  }
}

function subscribe(accountId: string, listener: () => void): () => void {
  let set = listeners.get(accountId);
  if (set === undefined) {
    set = new Set();
    listeners.set(accountId, set);
  }
  set.add(listener);
  return () => {
    set.delete(listener);
    if (set.size === 0) listeners.delete(accountId);
  };
}

/** One author's facts; a header re-renders only when this object changes. */
export function useAuthorFacts(accountId: string): AuthorFacts | undefined {
  return useSyncExternalStore(
    (listener) => subscribe(accountId, listener),
    () => facts.get(accountId),
    () => facts.get(accountId),
  );
}
