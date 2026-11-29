// F1: one author's name and look, read by that author's group header alone. A member list change
// publishes the facts it changed; every other header keeps its object and does not re-render.
// Facts are scoped to their Space and held by the timelines that publish them: two Spaces shown
// side by side never read each other's labels, and a Space's entries leave with its timeline.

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
  /** The author's account declares itself automated: a BOT badge by the name. */
  bot: boolean;
  /** An AI model operates the bot: an AI badge by the BOT badge (docs/design/bot-mcp.md 5.8). */
  ai?: boolean;
}

const facts = new Map<string, AuthorFacts>();
const listeners = new Map<string, Set<() => void>>();
/** Each key's publishers, newest last: the last one's facts are the ones shown. */
const holders = new Map<string, Map<object, AuthorFacts>>();
/** What each timeline last published, so a removed author leaves with it. */
const published = new Map<object, Set<string>>();

function keyOf(spaceId: string, accountId: string): string {
  return `${spaceId}:${accountId}`;
}

function sameFacts(a: AuthorFacts | undefined, b: AuthorFacts): boolean {
  return a !== undefined && a.name === b.name && a.roleLabel === b.roleLabel &&
    a.roleIsUserText === b.roleIsUserText && a.color === b.color &&
    a.badge?.icon === b.badge?.icon && a.badge?.roleName === b.badge?.roleName &&
    a.copiedName === b.copiedName && a.sameNameMember === b.sameNameMember && a.bot === b.bot &&
    (a.ai === true) === (b.ai === true);
}

/** Sets one key's newest facts; returns whether the visible facts changed. */
function hold(key: string, owner: object, next: AuthorFacts): boolean {
  let held = holders.get(key);
  if (held === undefined) {
    held = new Map();
    holders.set(key, held);
  }
  held.delete(owner);
  held.set(owner, next);
  const newest = [...held.values()].at(-1) ?? next;
  if (sameFacts(facts.get(key), newest)) return false;
  facts.set(key, newest);
  return true;
}

/** Drops one timeline's hold; returns whether the visible facts changed. */
function release(key: string, owner: object): boolean {
  const held = holders.get(key);
  if (held === undefined) return false;
  held.delete(owner);
  if (held.size === 0) {
    holders.delete(key);
    return facts.delete(key);
  }
  const newest = [...held.values()].at(-1);
  if (newest === undefined || sameFacts(facts.get(key), newest)) return false;
  facts.set(key, newest);
  return true;
}

function notify(changed: Iterable<string>): void {
  for (const key of changed) {
    for (const listener of listeners.get(key) ?? []) listener();
  }
}

/** Publishes every author whose facts changed, and wakes only those headers. */
export function publishAuthorFacts(
  spaceId: string,
  owner: object,
  entries: Iterable<readonly [string, AuthorFacts]>,
): void {
  const next = new Map<string, AuthorFacts>();
  for (const [accountId, author] of entries) next.set(keyOf(spaceId, accountId), author);
  const changed = new Set<string>();
  const previous = published.get(owner);
  if (previous !== undefined) {
    for (const key of previous) {
      if (!next.has(key) && release(key, owner)) changed.add(key);
    }
  }
  published.set(owner, new Set(next.keys()));
  for (const [key, author] of next) {
    if (hold(key, owner, author)) changed.add(key);
  }
  notify(changed);
}

/** A timeline unmounted: only its own facts leave, another timeline's or Space's stay. */
export function releaseAuthorFacts(owner: object): void {
  const previous = published.get(owner);
  if (previous === undefined) return;
  published.delete(owner);
  const changed = new Set<string>();
  for (const key of previous) {
    if (release(key, owner)) changed.add(key);
  }
  notify(changed);
}

/** One author's facts in one Space; for a first paint or a test, before a header subscribes. */
export function authorFactsFor(spaceId: string, accountId: string): AuthorFacts | undefined {
  return facts.get(keyOf(spaceId, accountId));
}

function subscribe(key: string, listener: () => void): () => void {
  let set = listeners.get(key);
  if (set === undefined) {
    set = new Set();
    listeners.set(key, set);
  }
  set.add(listener);
  return () => {
    set.delete(listener);
    if (set.size === 0) listeners.delete(key);
  };
}

/** One author's facts; a header re-renders only when this object changes. */
export function useAuthorFacts(spaceId: string, accountId: string): AuthorFacts | undefined {
  const key = keyOf(spaceId, accountId);
  return useSyncExternalStore(
    (listener) => subscribe(key, listener),
    () => facts.get(key),
    () => facts.get(key),
  );
}
