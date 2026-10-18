// The owner of `scopedJoins.ts` on every route (#35, #36): it reads this device's own join
// requests and the per-Space request counts at the account's start and again after every Space
// list, Space or account invalidation (one read at a time, a burst folded into one more), and
// says what changed in toasts. A request the Space answered says "You can now enter X" once the
// Space is in the list (Open goes there); a declined one says so; more requests in a Space the
// reader approves in raise a toast whose Review opens the Join requests sheet.

import { useEffect, useRef } from "react";
import { useNavigate } from "react-router";

import { buildSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import { scopedCancelPendingJoin, scopedJoinRequestCounts, scopedPendingJoins } from "../../bridge/scopedJoinBridge";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { toast } from "../../shared/ui/overlay/toast";

import { diffScopedJoins, scopedJoinsStore, type ScopedJoinsChange } from "./scopedJoins";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** The Spaces this device stopped waiting on itself, so their rows leave without a word. */
const cancelledHere = new Set<string>();
let refreshJoins: () => void = () => undefined;

/** Reads both lists again now (a request just sent, a request just answered here). */
export function refreshScopedJoins(): void {
  refreshJoins();
}

/** Stops waiting on `spaceId` (or dismisses its refusal); the row leaves silently. */
export async function cancelScopedPendingJoin(spaceId: string): Promise<void> {
  cancelledHere.add(spaceId);
  try {
    await scopedCancelPendingJoin(spaceId);
  } finally {
    refreshJoins();
  }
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
  const navigate = useNavigate();
  const latest = useRef({ messages, navigate, accountId });
  latest.current = { messages, navigate, accountId };

  useEffect(() => {
    scopedJoinsStore.getState().activate(accountId);
    cancelledHere.clear();
    let alive = true;
    let running = false;
    let again = false;
    // Answered requests whose Space is not in the list yet: told once it is.
    const answered = new Map<string, string | null>();

    const tell = (change: ScopedJoinsChange) => {
      const { messages: catalog, navigate: go, accountId: owner } = latest.current;
      const text: MessageCatalog["scopedSpaces"] = catalog.scopedSpaces;
      const name = (spaceName: string | null, spaceId: string) => spaceNameOf(spaceId) ?? spaceName ?? text.pendingJoinUnnamed;
      switch (change.kind) {
        case "answered":
          if (!inList(change.spaceId)) { answered.set(change.spaceId, change.spaceName); return; }
          toast.show({ tone: "positive", title: text.joinAnswered(name(change.spaceName, change.spaceId)), dedupeKey: `join-answered:${change.spaceId}`,
            action: { label: text.openSpace, onAction: () => void go(buildSpaceRoute(change.spaceId), { state: productLocationState(owner) }) } });
          return;
        case "declined":
          toast.show({ tone: "warning", title: text.joinDeclined(name(change.spaceName, change.spaceId)), dedupeKey: `join-declined:${change.spaceId}` });
          return;
        case "requests":
          toast.show({ tone: "info", title: text.joinRequestsArrived(change.count, name(null, change.spaceId)), dedupeKey: `join-requests:${change.spaceId}`,
            action: { label: text.joinRequestsReview, onAction: () => scopedJoinsStore.getState().openSheet(change.spaceId) } });
          return;
      }
    };

    const read = async () => {
      if (running) { again = true; return; }
      running = true;
      try {
        do {
          again = false;
          const [pending, counts] = await Promise.all([scopedPendingJoins(), scopedJoinRequestCounts()]);
          if (!alive || scopedJoinsStore.getState().accountId !== accountId) return;
          const before = scopedJoinsStore.getState().read;
          const next = { pending, counts };
          const changes = diffScopedJoins(before, next, cancelledHere);
          for (const join of before?.pending ?? []) if (!pending.some((row) => row.spaceId === join.spaceId)) cancelledHere.delete(join.spaceId);
          scopedJoinsStore.getState().apply(next);
          for (const change of changes) tell(change);
        } while (again && alive);
      } catch {
        // The lists stay as last read; the next invalidation reads them again.
      } finally {
        running = false;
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
      for (const [spaceId, spaceName] of answered) {
        if (!inList(spaceId)) continue;
        answered.delete(spaceId);
        tell({ kind: "answered", spaceId, spaceName });
      }
    });

    return () => {
      alive = false;
      unlisten?.();
      stopList();
      refreshJoins = () => undefined;
      scopedJoinsStore.getState().activate(null);
    };
  }, [accountId]);
}
