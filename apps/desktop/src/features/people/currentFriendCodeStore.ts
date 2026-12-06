import { useEffect, useRef } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { commandErrorCode } from "../../bridge/backend";
import { currentFriendShortCode, friendShortCode, type CurrentFriendShortCodeResponse } from "../../bridge/shortCodesBridge";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { FRIEND_CODE_REFRESH_MS, adoptFriendCode, friendCodeStore } from "./friendCodeStore";

export type CurrentFriendCodeEntry =
  | { accountId: string; phase: "loading" | "creating" }
  | { accountId: string; phase: "ready"; code: string | null }
  | { accountId: string; phase: "failed"; action: "peek" | "create"; errorCode: string };

/** Session-only local reads for the identity strip. Each account transition invalidates older work. */
export function createCurrentFriendCodeCache({ peek = currentFriendShortCode, create = friendShortCode,
  adopted = adoptFriendCode,
}: { peek?(accountId: string): Promise<CurrentFriendShortCodeResponse>;
  create?(): Promise<{ code: string }>; adopted?(accountId: string, code: string): void } = {}) {
  const store = createStore<{ entry: CurrentFriendCodeEntry | null }>(() => ({ entry: null }));
  let epoch = 0;
  let pending: Promise<void> | null = null;
  const current = (accountId: string, mine: number) => epoch === mine &&
    store.getState().entry?.accountId === accountId;
  const ready = (accountId: string, code: string | null) =>
    store.setState({ entry: { accountId, phase: "ready", code } });

  function read(accountId: string, retry = false): Promise<void> {
    const entry = store.getState().entry;
    if (entry?.accountId === accountId) {
      if (entry.phase === "creating" || (entry.phase === "loading" && !retry)) return pending ?? Promise.resolve();
      if (!retry) return Promise.resolve();
    }
    const mine = ++epoch;
    // Loading shows only on the first read: a refresh (focus, timer, invalidation) keeps the code
    // already known on screen, and a failed refresh keeps it too.
    const known = entry?.accountId === accountId && entry.phase === "ready" ? entry : null;
    if (known === null) store.setState({ entry: { accountId, phase: "loading" } });
    const reading = peek(accountId).then((answer) => {
      if (answer.accountId !== accountId) throw new Error("Current friend code account is stale");
      if (current(accountId, mine)) ready(accountId, answer.code);
    }).catch((error: unknown) => {
      if (known === null && current(accountId, mine)) store.setState({ entry: { accountId, phase: "failed", action: "peek",
        errorCode: commandErrorCode(error) } });
    }).finally(() => { if (current(accountId, mine)) pending = null; });
    pending = reading;
    return reading;
  }

  async function get(accountId: string, allowed: () => boolean): Promise<"ready" | "failed" | "stale"> {
    const entry = store.getState().entry;
    if (!allowed() || entry?.accountId !== accountId || entry.phase === "loading" || entry.phase === "creating") return "stale";
    const mine = ++epoch;
    store.setState({ entry: { accountId, phase: "creating" } });
    try {
      // Check native account ownership before the explicit creation/publication request.
      const before = await peek(accountId);
      if (!current(accountId, mine)) return "stale";
      if (before.accountId !== accountId || !allowed()) { ready(accountId, null); return "stale"; }
      if (before.code !== null) { ready(accountId, before.code); return "ready"; }
      await create();
      if (!current(accountId, mine)) return "stale";
      const after = await peek(accountId);
      if (!current(accountId, mine)) return "stale";
      if (after.accountId !== accountId) { ready(accountId, null); return "stale"; }
      if (after.code === null) throw new Error("Created friend code is unavailable");
      ready(accountId, after.code);
      adopted(accountId, after.code);
      return "ready";
    } catch (error: unknown) {
      if (!current(accountId, mine)) return "stale";
      store.setState({ entry: { accountId, phase: "failed", action: "create", errorCode: commandErrorCode(error) } });
      return "failed";
    }
  }
  return { store, read, get };
}

export const currentFriendCodes = createCurrentFriendCodeCache();

export function useCurrentFriendCode(accountId: string): CurrentFriendCodeEntry | null {
  const changedCode = useStore(friendCodeStore, (state) =>
    state.entry?.accountId === accountId && state.entry.phase === "ready" ? state.entry.code : null);
  const previous = useRef({ accountId, code: changedCode });
  useEffect(() => {
    let live = true, stop: (() => void) | null = null;
    const refresh = () => { if (live) void currentFriendCodes.read(accountId, true); };
    const visible = () => { if (document.visibilityState !== "hidden") refresh(); };
    refresh();
    // Local peeks never publish. Native expiry returns null; native renewals replace the shown code.
    const timer = setInterval(visible, FRIEND_CODE_REFRESH_MS);
    document.addEventListener("visibilitychange", visible);
    window.addEventListener("focus", visible);
    void listenForInvalidations(event => {
      if ((event.accountId === null || event.accountId === accountId) &&
        (event.full || event.scopes.some(scope => scope.kind === "account"))) refresh();
    }).then(unlisten => { if (live) stop = unlisten; else unlisten(); }, () => undefined);
    return () => { live = false; clearInterval(timer); stop?.();
      document.removeEventListener("visibilitychange", visible); window.removeEventListener("focus", visible); };
  }, [accountId]);
  useEffect(() => {
    const before = previous.current;
    previous.current = { accountId, code: changedCode };
    const entry = currentFriendCodes.store.getState().entry;
    if (changedCode !== null && before.accountId === accountId && before.code !== changedCode &&
      !(entry?.accountId === accountId && entry.phase === "ready" && entry.code === changedCode)) {
      void currentFriendCodes.read(accountId, true);
    }
  }, [accountId, changedCode]);
  return useStore(currentFriendCodes.store, (state) => state.entry?.accountId === accountId ? state.entry : null);
}
