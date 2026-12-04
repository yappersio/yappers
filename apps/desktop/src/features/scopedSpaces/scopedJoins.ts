// Join requests on both sides (#35, #36). This device's own requests: each Space it asked to join
// shows in the Spaces list as "Waiting for approval" (with Cancel) or "Request declined" (with
// Dismiss) until the backend admits it or the reader lets it go. The requests the reader can
// approve: a count per Space, for the badge on the Space and the Join requests sheet.
//
// The backend keeps both lists and polls for the answers; the UI reads them again on every Space
// list, Space or account invalidation (`useScopedJoinsOwner.tsx`) and compares one read with the
// last (`diffScopedJoins`) to say what changed: a request answered, a declined one, more requests.
// Pure rules and a plain store; the owner wires them to the bridge, the toasts and the router.

import { createStore } from "zustand/vanilla";
import { useMemo } from "react";
import { useStore } from "zustand";

import type { ScopedJoinRequestCount, ScopedPendingJoin } from "../../bridge/scopedJoinBridge";

export function scopedJoinKey(join: Pick<ScopedPendingJoin, "spaceId" | "requestedAtMs">): string {
  return `${join.spaceId}:${join.requestedAtMs}`;
}

export interface ScopedJoinsRead {
  pending: readonly ScopedPendingJoin[];
  counts: readonly ScopedJoinRequestCount[];
}

export type ScopedJoinsChange =
  /** A waiting request is gone without the reader cancelling it: the Space admitted the reader. */
  | { kind: "answered"; spaceId: string; spaceName: string | null }
  | { kind: "declined"; spaceId: string; spaceName: string | null }
  /** More requests wait in a Space the reader can approve in. */
  | { kind: "requests"; spaceId: string; count: number };

/**
 * What changed from `before` to `after`. The first read (`before` null) says nothing: requests
 * that waited before the app started are shown, not announced. `cancelled` holds the Spaces the
 * reader itself stopped waiting on, whose rows leave silently.
 */
export function diffScopedJoins(
  before: ScopedJoinsRead | null,
  after: ScopedJoinsRead,
  cancelled: ReadonlySet<string>,
): ScopedJoinsChange[] {
  if (before === null) return [];
  const changes: ScopedJoinsChange[] = [];
  const now = new Map(after.pending.map((join) => [join.spaceId, join]));
  for (const join of before.pending) {
    if (join.status !== "waiting") continue;
    const next = now.get(join.spaceId);
    if (next === undefined) {
      if (!cancelled.has(scopedJoinKey(join))) changes.push({ kind: "answered", spaceId: join.spaceId, spaceName: join.spaceName });
    } else if (next.requestedAtMs === join.requestedAtMs && next.status === "declined") {
      changes.push({ kind: "declined", spaceId: join.spaceId, spaceName: next.spaceName ?? join.spaceName });
    }
  }
  const counted = new Map(before.counts.map((entry) => [entry.spaceId, entry.count]));
  for (const entry of after.counts) {
    if (entry.count > (counted.get(entry.spaceId) ?? 0)) changes.push({ kind: "requests", spaceId: entry.spaceId, count: entry.count });
  }
  return changes;
}

export interface ScopedJoinsState {
  accountId: string | null;
  /** The last read; `null` before the first one lands. */
  read: ScopedJoinsRead | null;
  /** The Space whose Join requests sheet is open. */
  sheetSpaceId: string | null;
  /**
   * Requests just answered (the Space admitted the reader) whose Space is not in the Space list
   * yet: the switcher keeps their pending tile until the Space takes its place, so the tile never
   * blinks out between the two reads.
   */
  settling: readonly ScopedPendingJoin[];
  activate(accountId: string | null): void;
  apply(read: ScopedJoinsRead): void;
  settle(join: ScopedPendingJoin): void;
  unsettle(spaceId: string): void;
  openSheet(spaceId: string | null): void;
}

export const scopedJoinsStore = createStore<ScopedJoinsState>()((set) => ({
  accountId: null,
  read: null,
  sheetSpaceId: null,
  settling: [],
  activate: (accountId) => set({ accountId, read: null, sheetSpaceId: null, settling: [] }),
  apply: (read) => set({ read }),
  settle: (join) => set((state) => ({ settling: [...state.settling.filter((row) => row.spaceId !== join.spaceId), join] })),
  unsettle: (spaceId) => set((state) => state.settling.some((row) => row.spaceId === spaceId)
    ? { settling: state.settling.filter((row) => row.spaceId !== spaceId) } : state),
  openSheet: (sheetSpaceId) => set({ sheetSpaceId }),
}));

export function useScopedJoins<Selected>(selector: (state: ScopedJoinsState) => Selected): Selected {
  return useStore(scopedJoinsStore, selector);
}

const NO_PENDING: readonly ScopedPendingJoin[] = [];

/** This device's own requests that are not yet Spaces it is in. */
export function useScopedPendingJoins(): readonly ScopedPendingJoin[] {
  return useScopedJoins((state) => state.read?.pending ?? NO_PENDING);
}

/** How many join requests wait in `spaceId` for the reader (0 without the permission). */
export function useScopedJoinRequestCount(spaceId: string | null): number {
  return useScopedJoins((state) =>
    spaceId === null ? 0 : (state.read?.counts.find((entry) => entry.spaceId === spaceId)?.count ?? 0));
}

/**
 * The requests the switcher shows as pending Spaces: every unanswered one, then the answered ones
 * still waiting for their Space to reach the list (one entry per Space).
 */
export function useSwitcherPendingJoins(): readonly ScopedPendingJoin[] {
  const pending = useScopedPendingJoins();
  const settling = useScopedJoins((state) => state.settling);
  return useMemo(() => settling.length === 0 ? pending
    : [...pending, ...settling.filter((join) => !pending.some((row) => row.spaceId === join.spaceId))],
  [pending, settling]);
}
