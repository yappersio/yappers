// The Spaces their owner deleted, as this device learns of them (test round 1,
// T29a). The backend keeps a deleted Space in a member's Space list, marked
// `archived`, until the member leaves it; the owner's own copy is not listed
// at all. So a member's list is split here, where the fetch that read it holds
// it: the live Spaces are what every surface shows, and each deleted one is
// remembered (the route words its departure notice from that) and queued for
// `useScopedDeletedSpaces`, which tells the member once and leaves the Space on
// their behalf. The queue is a plain module store because the fetch is not a
// component: `subscribeDeletedScopedSpaces` wakes the handler that drains it.

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";

/** A Space the list showed as deleted by its owner, and the account whose list it was. */
export interface DeletedScopedSpace {
  accountId: string;
  spaceId: string;
  name: string;
}

/** How many deleted Spaces this session remembers at once (oldest out). */
const REMEMBERED_DELETED = 256;

const deleted = new Map<string, string>();
const pending = new Map<string, DeletedScopedSpace>();
const listeners = new Set<() => void>();

function remember(spaceId: string, name: string): void {
  deleted.delete(spaceId);
  deleted.set(spaceId, name);
  if (deleted.size <= REMEMBERED_DELETED) return;
  const oldest = deleted.keys().next().value;
  if (oldest !== undefined) deleted.delete(oldest);
}

/**
 * The Spaces of a list response that are still live. Each one the owner
 * deleted is remembered and, for a member, queued for `accountId` (`null`
 * before any account is active, and then nothing is queued). The owner never
 * sees its own deleted Space listed, and could not leave it if it did.
 */
export function liveScopedSpaces(
  accountId: string | null,
  spaces: readonly ScopedSpaceSummary[],
): ScopedSpaceSummary[] {
  const live: ScopedSpaceSummary[] = [];
  let queued = false;
  for (const space of spaces) {
    if (!space.archived) {
      live.push(space);
      continue;
    }
    remember(space.spaceId, space.name);
    if (accountId === null || space.isOwner) continue;
    pending.set(space.spaceId, { accountId, spaceId: space.spaceId, name: space.name });
    queued = true;
  }
  if (queued) for (const listener of [...listeners]) listener();
  return live;
}

/** Whether this session learned that the Space was deleted. */
export function wasScopedSpaceDeleted(spaceId: string): boolean {
  return deleted.has(spaceId);
}

/** The deleted Spaces queued for `accountId`, removed from the queue; another account's are dropped. */
export function takeDeletedScopedSpaces(accountId: string): DeletedScopedSpace[] {
  const taken = [...pending.values()].filter((space) => space.accountId === accountId);
  pending.clear();
  return taken;
}

/** Calls `listener` whenever a fetch queues a deleted Space; the returned function stops it. */
export function subscribeDeletedScopedSpaces(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Forgets everything (tests). */
export function resetDeletedScopedSpaces(): void {
  deleted.clear();
  pending.clear();
  listeners.clear();
}
