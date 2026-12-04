// The owner of `scopedJoins.ts` on every route (#35, #36): it reads this device's own join
// requests and the per-Space request counts at the account's start and again after every Space
// list, Space or account invalidation (one read at a time, a burst folded into one more), and
// publishes answered requests through the notification registry once their Space is available.
// Individual admin requests are owned by the inbox source reader, avoiding duplicate alerts.

import { toast } from "../../shared/ui/overlay/toast";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useEffect, useRef } from "react";
import { publishInboxEvent } from "../../app/notifications/inboxPublisher";
import { scopedCancelPendingJoin, scopedJoinRequestCounts, scopedPendingJoins } from "../../bridge/scopedJoinBridge";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { useI18n } from "../../i18n/I18nProvider";

import { scopedJoinKey, diffScopedJoins, scopedJoinsStore, type ScopedJoinsChange } from "./scopedJoins";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** The Spaces this device stopped waiting on itself, so their rows leave without a word. */
const cancelledHere = new Set<string>();
const removedHere = new Set<string>();
let mutationGeneration = 0, ownerGeneration = 0;
const SETTLE_LIMIT_MS = 10_000;
let refreshJoins: () => void = () => undefined;

/** Reads both lists again now (a request just sent, a request just answered here). */
export function refreshScopedJoins(): void {
  refreshJoins();
}

/** Stops waiting on `spaceId` (or dismisses its refusal); the row leaves silently. */
export async function cancelScopedPendingJoin(spaceId: string, requestedAtMs: number): Promise<void> {
  const owner = scopedJoinsStore.getState().accountId, session = ownerGeneration;
  const key = scopedJoinKey({ spaceId, requestedAtMs });
  const shown = scopedJoinsStore.getState().read?.pending.find(join => join.spaceId === spaceId);
  if (shown?.requestedAtMs !== requestedAtMs) return;
  mutationGeneration++;
  cancelledHere.add(key);
  try {
    await scopedCancelPendingJoin(spaceId);
  } catch (error) {
    if (ownerGeneration === session && scopedJoinsStore.getState().accountId === owner) cancelledHere.delete(key);
    throw error;
  }
  const state = scopedJoinsStore.getState();
  if (state.accountId !== owner || ownerGeneration !== session) return;
  mutationGeneration++;
  removedHere.add(key);
  if (state.read !== null) state.apply({ ...state.read,
    pending: state.read.pending.filter(join => scopedJoinKey(join) !== key) });
  refreshJoins();
}

function spaceNameOf(spaceId: string): string | null {
  const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
  return list?.kind === "spaceList" ? (list.spaces.find((space) => space.spaceId === spaceId)?.name ?? null) : null;
}

function inList(spaceId: string): boolean {
  const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
  return list?.kind === "spaceList" && list.spaces.some((space) => space.spaceId === spaceId && space.isMember);
}

export function useScopedJoinsOwner(accountId: string): void {
  const { messages } = useI18n();
  const latest = useRef(messages);
  latest.current = messages;

  useEffect(() => {
    ownerGeneration++;
    scopedJoinsStore.getState().activate(accountId);
    cancelledHere.clear();
    removedHere.clear();
    let alive = true;
    let running = false;
    let again = false;
    // Answered requests whose Space is not in the list yet: told once it is.
    const answered = new Map<string, { spaceName: string | null; requestedAtMs: number }>();
    const settleTimers = new Map<string, number>();

    const tell = (change: ScopedJoinsChange, requestedAtMs: number) => {
      if (change.kind === "requests") return;
      if (change.kind === "answered" && !inList(change.spaceId)) {
        answered.set(change.spaceId, { spaceName: change.spaceName, requestedAtMs });
        return;
      }
      publishInboxEvent(accountId, {
        id: `join-answer:${change.spaceId}:${requestedAtMs}`,
        kind: change.kind === "answered" ? "joinApproved" : "joinDeclined",
        at: Date.now(), actor: "",
        context: spaceNameOf(change.spaceId) ?? change.spaceName ?? latest.current.scopedSpaces.pendingJoinUnnamed,
        source: { type: "ownJoin", space: change.spaceId, requestedAt: requestedAtMs, verdict: change.kind === "answered" ? "approved" : "declined" },
        ext: {},
      });
    };

    const read = async () => {
      if (running) { again = true; return; }
      running = true;
      try {
        do {
          again = false;
          const generation = mutationGeneration;
          const [pending, counts] = await Promise.all([scopedPendingJoins(), scopedJoinRequestCounts()]);
          if (!alive || scopedJoinsStore.getState().accountId !== accountId) return;
          if (generation !== mutationGeneration || again) { again = true; continue; }
          const before = scopedJoinsStore.getState().read;
          const next = { pending: pending.filter(join => !removedHere.has(scopedJoinKey(join))), counts };
          const changes = diffScopedJoins(before, next, cancelledHere);
          for (const id of removedHere) if (!pending.some(row => scopedJoinKey(row) === id)) {
            cancelledHere.delete(id);
            removedHere.delete(id);
          }
          scopedJoinsStore.getState().apply(next);
          for (const change of changes) {
            const was = before?.pending.find(join => join.spaceId === change.spaceId);
            // The switcher's pending tile stays until the admitted Space is in the list (never past 10 s).
            if (change.kind === "answered" && was !== undefined && !inList(change.spaceId)) {
              scopedJoinsStore.getState().settle(was);
              settleTimers.set(change.spaceId, window.setTimeout(() => scopedJoinsStore.getState().unsettle(change.spaceId), SETTLE_LIMIT_MS));
            }
            tell(change, was?.requestedAtMs ?? 0);
          }
        } while (again && alive);
      } catch (error) {
        if (alive && scopedJoinsStore.getState().accountId === accountId) {
          toast.show({ tone: "danger", title: latest.current.scopedSpaces.errorMessage(commandErrorCode(error)),
            dedupeKey: "pending-joins-refresh" });
        }
      } finally {
        running = false;
        if (again && alive) void read();
      }
    };
    refreshJoins = () => void read();
    void read();

    let unlisten: (() => void) | null = null;
    void listenForInvalidations((event) => {
      if (event.accountId !== null && event.accountId !== accountId) return;
      if (event.full || event.scopes.some((scope) => scope.kind === "account" || scope.kind === "spaceList" || scope.kind === "space")) void read();
    }).then((stop) => { if (alive) unlisten = stop; else stop(); }, () => undefined);

    // An answered request is told when its Space reaches the list.
    const stopList = scopedSpaceQueryStore.subscribe(() => {
      for (const [spaceId, { spaceName, requestedAtMs }] of answered) {
        if (!inList(spaceId)) continue;
        answered.delete(spaceId);
        scopedJoinsStore.getState().unsettle(spaceId);
        tell({ kind: "answered", spaceId, spaceName }, requestedAtMs);
      }
    });

    return () => {
      alive = false;
      ownerGeneration++;
      for (const timer of settleTimers.values()) window.clearTimeout(timer);
      unlisten?.();
      stopList();
      refreshJoins = () => undefined;
      scopedJoinsStore.getState().activate(null);
    };
  }, [accountId]);
}
