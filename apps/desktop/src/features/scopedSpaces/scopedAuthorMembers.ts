// The member rows of the authors a view shows, read by id (G7-01's `scopedSpaceMembersById`) when
// the Space's member list does not hold them: a Workspace channel window names its authors, with
// their roles and the not-a-friend mark, without reading a 5,000-member roster. The rows are kept
// per Space and shared by every window of it; the ids that every window asks in one task are read
// together, at most SCOPED_MEMBER_PAGE_MAX at a time, and none twice. A Space's invalidation reads
// again only the rows a view still shows (`refresh`), and drops the rest.

import { useEffect, useMemo } from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import { SCOPED_MEMBER_PAGE_MAX, scopedSpaceMembersById, type ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { marksOfMembers, publishPhotoMarks } from "../../state/photos/personPhotos";

import { scopedMembersKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, type ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export interface ScopedAuthorState {
  accountId: string | null;
  /** Rows by Space, then by account. */
  rows: Readonly<Record<string, Readonly<Record<string, ScopedSpaceMember>>>>;
}

export interface ScopedAuthorMembers {
  store: StoreApi<ScopedAuthorState>;
  /** Leases `accountIds` of `spaceId` for a view and reads the ones nothing holds; returns the release. */
  lease(accountId: string, spaceId: string, accountIds: readonly string[]): () => void;
  /** A Space's invalidation: `accountIds` whose cards changed, or `null` for any change in the Space. */
  refresh(spaceId: string, accountIds: readonly string[] | null): void;
  /** Every Space at once (a dropped or coalesced event). */
  refreshAll(): void;
  /** Resolves once every read asked so far has settled (tests). */
  settled(): Promise<void>;
}

interface Dependencies {
  query: ScopedSpaceQueryStore;
  read(spaceId: string, accountIds: readonly string[]): Promise<ScopedSpaceMember[]>;
  /** Where read rows' photos are announced. */
  photos?(spaceId: string, rows: readonly ScopedSpaceMember[]): void;
}

export function createScopedAuthorMembers({ query, read, photos }: Dependencies): ScopedAuthorMembers {
  const store = createStore<ScopedAuthorState>()(() => ({ accountId: null, rows: {} }));
  /** spaceId -> accountId -> views that show it. */
  const leases = new Map<string, Map<string, number>>();
  const queued = new Map<string, Set<string>>();
  const reading = new Map<string, Set<string>>();
  const changedDuringRead = new Map<string, Set<string>>();
  /** Asked and no current member: not asked again until the Space changes. */
  const absent = new Map<string, Set<string>>();
  const inFlight = new Set<Promise<void>>();
  let scheduled = false;

  const setOf = (map: Map<string, Set<string>>, spaceId: string) => {
    let set = map.get(spaceId);
    if (set === undefined) map.set(spaceId, (set = new Set()));
    return set;
  };

  function reset(accountId: string | null): void {
    leases.clear(); queued.clear(); reading.clear(); changedDuringRead.clear(); absent.clear();
    store.setState({ accountId, rows: {} });
  }

  /** Whether `accountId`'s row is held already, by the member list or here. */
  function held(spaceId: string, accountId: string): boolean {
    if (store.getState().rows[spaceId]?.[accountId] !== undefined) return true;
    const list = query.getState().entries[scopedMembersKey(spaceId)];
    return list?.kind === "members" && list.members.some((member) => member.accountId === accountId);
  }

  function ask(spaceId: string, accountIds: Iterable<string>, again = false): void {
    const wanted = setOf(queued, spaceId);
    for (const accountId of accountIds) {
      if (reading.get(spaceId)?.has(accountId)) {
        if (again) setOf(changedDuringRead, spaceId).add(accountId);
        continue;
      }
      if (absent.get(spaceId)?.has(accountId)) continue;
      if (!again && held(spaceId, accountId)) continue;
      wanted.add(accountId);
    }
    if (wanted.size === 0) { queued.delete(spaceId); return; }
    if (scheduled) return;
    scheduled = true;
    queueMicrotask(flush);
  }

  function flush(): void {
    scheduled = false;
    const owner = store.getState().accountId;
    for (const [spaceId, wanted] of queued) {
      const ids = [...wanted];
      for (let start = 0; start < ids.length; start += SCOPED_MEMBER_PAGE_MAX) {
        const batch = ids.slice(start, start + SCOPED_MEMBER_PAGE_MAX);
        const busy = setOf(reading, spaceId);
        batch.forEach((accountId) => busy.add(accountId));
        const run = read(spaceId, batch).then(
          (members) => {
            if (store.getState().accountId !== owner || reading.get(spaceId) !== busy) return;
            const found = new Set(members.map((member) => member.accountId));
            const missing = setOf(absent, spaceId);
            for (const accountId of batch) if (!found.has(accountId)) missing.add(accountId);
            if (members.length === 0) return;
            photos?.(spaceId, members);
            store.setState((state) => ({
              rows: {
                ...state.rows,
                [spaceId]: { ...state.rows[spaceId], ...Object.fromEntries(members.map((member) => [member.accountId, member])) },
              },
            }));
          },
          () => {
            // Unread rows stay unnamed until the Space changes, so a failing read is not retried in a loop.
            if (reading.get(spaceId) === busy) batch.forEach((accountId) => setOf(absent, spaceId).add(accountId));
          },
        ).finally(() => {
          inFlight.delete(run);
          if (reading.get(spaceId) !== busy) return;
          batch.forEach((accountId) => busy.delete(accountId));
          // A card may arrive after this read captured an unnamed row. Coalesce
          // all changes during the read into one follow-up for the affected ids.
          const changed = batch.filter((id) => changedDuringRead.get(spaceId)?.delete(id));
          if (changed.length > 0) refresh(spaceId, changed);
        });
        inFlight.add(run);
      }
    }
    queued.clear();
  }

  function lease(accountId: string, spaceId: string, accountIds: readonly string[]): () => void {
    if (store.getState().accountId !== accountId) reset(accountId);
    const counts = leases.get(spaceId) ?? new Map<string, number>();
    leases.set(spaceId, counts);
    const ids = [...new Set(accountIds)];
    for (const id of ids) counts.set(id, (counts.get(id) ?? 0) + 1);
    // Rows no view shows any more go once a Space holds more than a page of them.
    const rows = store.getState().rows[spaceId];
    if (rows !== undefined && Object.keys(rows).length > SCOPED_MEMBER_PAGE_MAX) {
      const kept = Object.fromEntries(Object.entries(rows).filter(([id]) => counts.has(id)));
      store.setState((state) => ({ rows: { ...state.rows, [spaceId]: kept } }));
    }
    ask(spaceId, ids);
    let released = false;
    return () => {
      if (released || leases.get(spaceId) !== counts) return;
      released = true;
      for (const id of ids) {
        const count = counts.get(id) ?? 0;
        if (count > 1) counts.set(id, count - 1);
        else counts.delete(id);
      }
    };
  }

  function refresh(spaceId: string, accountIds: readonly string[] | null): void {
    const rows = store.getState().rows[spaceId];
    const shown = leases.get(spaceId) ?? new Map<string, number>();
    if (accountIds !== null) {
      const changed = accountIds.filter((id) => shown.has(id) || rows?.[id] !== undefined);
      changed.forEach((id) => absent.get(spaceId)?.delete(id));
      if (changed.length > 0) ask(spaceId, changed, true);
      return;
    }
    absent.delete(spaceId);
    if (rows !== undefined) {
      const kept = Object.fromEntries(Object.entries(rows).filter(([id]) => shown.has(id)));
      store.setState((state) => ({ rows: { ...state.rows, [spaceId]: kept } }));
    }
    if (shown.size > 0) ask(spaceId, shown.keys(), true);
  }

  function refreshAll(): void {
    for (const spaceId of new Set([...leases.keys(), ...Object.keys(store.getState().rows)])) refresh(spaceId, null);
  }

  async function settled(): Promise<void> {
    while (scheduled || inFlight.size > 0) {
      await Promise.resolve();
      await Promise.all([...inFlight]);
    }
  }

  return { store, lease, refresh, refreshAll, settled };
}

export const scopedAuthorMembers = createScopedAuthorMembers({
  query: scopedSpaceQueryStore,
  read: (spaceId, accountIds) => scopedSpaceMembersById(spaceId, accountIds),
  photos: (spaceId, rows) => publishPhotoMarks(marksOfMembers(spaceId, rows)),
});

const NO_ROWS: Readonly<Record<string, ScopedSpaceMember>> = {};

/**
 * `members` (the Space's member list as loaded, or `null`) with the rows of `authorIds` it lacks,
 * read by id and shared with every other view of `spaceId`.
 */
export function useScopedAuthorMembers(
  accountId: string,
  spaceId: string,
  members: readonly ScopedSpaceMember[] | null,
  authorIds: readonly string[],
): readonly ScopedSpaceMember[] | null {
  const signature = useMemo(() => [...new Set(authorIds)].sort().join("\n"), [authorIds]);
  useEffect(() => {
    if (!spaceId || !signature) return;
    return scopedAuthorMembers.lease(accountId, spaceId, signature.split("\n"));
  }, [accountId, spaceId, signature]);
  const rows = useStore(scopedAuthorMembers.store, (state) =>
    state.accountId === accountId ? (state.rows[spaceId] ?? NO_ROWS) : NO_ROWS,
  );
  return useMemo(() => {
    const extra = Object.values(rows);
    if (extra.length === 0) return members;
    const listed = new Set((members ?? []).map((member) => member.accountId));
    const missing = extra.filter((member) => !listed.has(member.accountId));
    return missing.length === 0 ? members : [...(members ?? []), ...missing];
  }, [members, rows]);
}
